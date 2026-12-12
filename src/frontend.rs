use crate::cpu;
use crate::cpu::Cpu;
use crate::device::blanking::BlankingRegister;
use crate::device::keyboard::{Keyboard, KeyboardEmulation};
use crate::device::sid::Sid;
use crate::device::uart::{UART_END, UART1_BASE, UART2_BASE, Uart, UartSource};
use crate::device::via::Via;
use crate::device::vid::{self, Color};
use crate::device::vid::{HEIGHT, WIDTH};
use crate::memory::Memory;
use crate::memory::contiguous::Contiguous;
use crate::memory::mapped::MappedMemory;
use log::{debug, info};
use pixels::{Pixels, ScalingMode, SurfaceTexture};
use std::io::{BufRead, Cursor};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, DeviceId, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};
use winit_input_helper::WinitInputHelper;

pub const RAM_SIZE: u16 = 0xA000;
pub const PROPELLER_RAM_SIZE: u16 = 0x4000;
pub const ROM_SIZE: u16 = 0x2000;
pub const RAM_START: u16 = 0x0000;
pub const PROPELLER_RAM_START: u16 = RAM_START + RAM_SIZE;
pub const ROM_START: u16 = RAM_START + RAM_SIZE + PROPELLER_RAM_SIZE;
pub const FREE_RAM_START: u16 = 0x0200;

pub const CODYBASIC: &[u8] = include_bytes!("codybasic.bin");

#[derive(Debug)]
pub struct FrontendOptions {
    pub memory_map: Vec<MemoryMapEntry>,
    pub uart1: Option<DataSource>,
    pub physical_keyboard: bool,
    pub fast: bool,
    pub writable_vectors: bool,
    pub palette: [Color; 16],
    pub no_sound: bool,
    pub dc_blocker_parameter: Option<f64>,
    pub debugger: Option<DebuggerType>,
    /// Try to guess reset vector based on memory map
    pub guess_reset_vector: bool,
    /// Initialize RAM with random bytes
    pub random_ram: bool,
}

#[derive(Debug)]
pub enum DebuggerType {
    /// Builtin debugger with an overlay in the emulator window
    Builtin,
    /// External debugger via gdbstub on the given TCP port
    Gdbstub { port: u16 },
}

#[derive(Debug)]
pub struct MemoryMapEntry {
    pub source: DataSource,
    pub target: MemoryMapEntryTarget,
}

#[derive(Debug)]
pub enum DataSource {
    File(PathBuf),
    Bytes(Vec<u8>),
    Offset {
        source: Box<DataSource>,
        pos: usize,
        length: Option<usize>,
    },
    NormalizedLineEndings(Box<DataSource>),
}

impl std::fmt::Display for DataSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DataSource::File(path) => write!(f, "file {}", path.display())?,
            DataSource::Bytes(_) => write!(f, "bytes")?,
            DataSource::Offset {
                source,
                pos,
                length: None,
            } => write!(f, "{source} @{pos:03X}")?,
            DataSource::Offset {
                source,
                pos,
                length: Some(length),
            } => write!(f, "{source} @0x{pos:032} with length 0x{length:04X}")?,
            DataSource::NormalizedLineEndings(source) => {
                write!(f, "{source} with normalized line endings")?
            }
        }
        Ok(())
    }
}

impl DataSource {
    fn read(&self) -> std::io::Result<Vec<u8>> {
        match self {
            DataSource::File(path) => std::fs::read(path),
            DataSource::Bytes(bytes) => Ok(bytes.clone()),
            DataSource::Offset {
                source,
                pos,
                length,
            } => {
                let all_bytes = source.read()?;
                if *pos >= all_bytes.len() {
                    return Err(std::io::Error::other("out of range".to_string()));
                }
                if let Some(length) = length {
                    let end = all_bytes.len().min(*pos + *length);
                    Ok(all_bytes[*pos..end].to_vec())
                } else {
                    Ok(all_bytes[*pos..].to_vec())
                }
            }
            DataSource::NormalizedLineEndings(source) => {
                let mut bytes = Cursor::new(source.read()?);
                let mut result = vec![];
                loop {
                    let mut buf = vec![];
                    let bytes_read = bytes.read_until(b'\n', &mut buf)?;
                    if bytes_read == 0 {
                        break;
                    }

                    if buf.ends_with(b"\n") {
                        buf.pop();
                        if buf.ends_with(b"\r") {
                            buf.pop();
                        }
                    }

                    // CodyBASIC does not accept empty lines
                    if buf.is_empty() {
                        continue;
                    }

                    result.append(&mut buf);
                    result.push(b'\n');
                }
                result.push(b'\n'); // CodyBASIC requires an additional newline at the end
                Ok(result)
            }
        }
    }
}

#[derive(Debug)]
pub enum MemoryMapEntryTarget {
    Cartridge,
    Target { pos: u16, end: Option<u16> },
}

pub fn start(options: FrontendOptions) -> Result<(), Box<dyn std::error::Error>> {
    let mut memory = MappedMemory::new();
    {
        let mut ram = Contiguous::new_ram(RAM_SIZE);
        if options.random_ram {
            info!("Filling RAM with random bytes");
            rand::fill(&mut ram.memory);
        }

        let propeller_ram = Contiguous::new_ram(PROPELLER_RAM_SIZE);
        let rom = Contiguous::new_rom(ROM_SIZE);
        memory.add_memory(RAM_START, PROPELLER_RAM_START - 1, ram);
        memory.add_memory(PROPELLER_RAM_START, ROM_START - 1, propeller_ram);
        memory.add_memory(ROM_START, 0xFFFF, rom);
        if options.writable_vectors {
            // make vectors writable
            memory.add_memory(
                cpu::NMI_VECTOR,
                0xFFFF,
                Contiguous::new_ram(0xFFFF - cpu::NMI_VECTOR + 1),
            );
        }
    }

    let mut load_addresses = vec![];
    let mut cartridge_load_addresses = vec![];
    let mut ram_load_addresses = vec![];
    let mut written_to_reset_vector = false;
    for e in &options.memory_map {
        let mut data = match e.source.read() {
            Ok(data) => data,
            Err(err) => {
                info!("Error while reading data from {}: {err}", e.source);
                return Err(err.into());
            }
        };
        info!("Got {} bytes from {}", data.len(), e.source);
        assert!(!data.is_empty());

        let mut is_cartridge = false;
        let (start, end) = match &e.target {
            MemoryMapEntryTarget::Cartridge => {
                is_cartridge = true;
                info!("Interpreting as cartridge (first four bytes are header)");
                assert!(data.len() >= 4, "cartridge header must be at least 4 bytes");
                let cartridge_load_address = u16::from_le_bytes(
                    data[0..2]
                        .try_into()
                        .expect("cartridge header must be at least 4 bytes"),
                );
                let cartridge_end_address = u16::from_le_bytes(
                    data[2..4]
                        .try_into()
                        .expect("cartridge header must be at least 4 bytes"),
                );
                let len = (cartridge_end_address as usize)
                    .checked_sub(cartridge_load_address as usize)
                    .and_then(|len| len.checked_add(1))
                    .expect("cartridge start address must be <= end address");
                assert!(
                    data.len() - 4 >= len,
                    "cartridge data len {} must be >= implied header len {len}",
                    data.len() - 4
                );
                data = data[4..len + 4].to_vec();
                (cartridge_load_address, cartridge_end_address)
            }
            MemoryMapEntryTarget::Target { pos, end } => {
                let max_end = (*pos as usize + data.len() - 1) as u16;
                let end = if let Some(end) = end {
                    (*end).min(max_end)
                } else {
                    max_end
                };
                if (*pos <= FREE_RAM_START && end >= FREE_RAM_START) || *pos == PROPELLER_RAM_START
                {
                    ram_load_addresses.push(*pos);
                }

                (*pos, end)
            }
        };

        assert!(
            start <= end && ((end - start) as usize) < data.len(),
            "target area must be of equals or smaller size as the source data"
        );
        info!(
            "Writing {} bytes to 0x{start:04X}-0x{end:04X}",
            end as usize - start as usize + 1
        );

        // heuristic for valid memory locations
        if start <= FREE_RAM_START && end >= FREE_RAM_START {
            // everything before this address is zeropage/stack and should not contain executable code
            load_addresses.push(FREE_RAM_START);
            if is_cartridge {
                cartridge_load_addresses.push(FREE_RAM_START);
            }
        } else if (FREE_RAM_START..cpu::NMI_VECTOR).contains(&start) {
            // the vectors at the end of memory should not contain executable code
            load_addresses.push(start);
            if is_cartridge {
                cartridge_load_addresses.push(start);
            }
        }

        for (target_address, value) in (start..=end).zip(data) {
            if (cpu::RESET_VECTOR..=cpu::RESET_VECTOR + 1).contains(&target_address) {
                written_to_reset_vector = true;
            }

            memory.force_write_u8(target_address, value);
        }
    }

    if options.guess_reset_vector {
        if !written_to_reset_vector && load_addresses.len() == 1 {
            let load_address = load_addresses[0];
            info!(
                "Using load address 0x{load_address:04X} as reset vector, because the reset vector was not written to"
            );
            memory.force_write_u16(cpu::RESET_VECTOR, load_address);
        } else if cartridge_load_addresses.len() == 1 {
            let load_address = cartridge_load_addresses[0];
            info!("Using cartridge load address 0x{load_address:04X} as reset vector");
            memory.force_write_u16(cpu::RESET_VECTOR, load_address);
        } else if ram_load_addresses.len() == 1 {
            let load_address: u16 = ram_load_addresses[0];
            info!("Using ram load address 0x{load_address:04X} as reset vector");
            memory.force_write_u16(cpu::RESET_VECTOR, load_address);
        }
    }
    drop(load_addresses);
    drop(cartridge_load_addresses);

    let via = Via::default();
    let key_state = Rc::clone(via.get_key_state());
    memory.add_memory(0x9F00, 0x9F0F, via);

    #[cfg(feature = "sound")]
    let sid = if options.no_sound {
        Sid::new_without_output()
    } else {
        info!("Initializing sound");
        match Sid::new_with_output(options.dc_blocker_parameter.map(|p| p as rodio::Sample)) {
            Ok(sid) => sid,
            Err(e) => {
                log::error!("Error initializing sound: {e}");
                return Err(e);
            }
        }
    };
    #[cfg(not(feature = "sound"))]
    let sid = Sid::new_without_output();
    memory.add_memory(0xD400, 0xD41C, sid);

    // TODO: better UART support
    let uart1_data: Vec<u8> = if let Some(source) = &options.uart1 {
        info!("Loading UART1 from {source:?}");
        let bytes = source.read()?;
        info!("Got {} bytes of UART1 data", bytes.len());
        bytes
    } else {
        vec![]
    };
    let uart1 = Uart::new(UartSource::new(uart1_data));
    let (_uart1_rx, _uart1_tx) = (
        Rc::clone(uart1.get_receive_buffer()),
        Rc::clone(uart1.get_transmit_buffer()),
    );
    memory.add_memory(UART1_BASE, UART1_BASE + UART_END - 1, uart1);
    let uart2 = Uart::new(UartSource::empty());
    let (_uart2_rx, _uart2_tx) = (
        Rc::clone(uart2.get_receive_buffer()),
        Rc::clone(uart2.get_transmit_buffer()),
    );
    memory.add_memory(UART2_BASE, UART2_BASE + UART_END - 1, uart2);

    memory.add_memory(0xD000, 0xD000, BlankingRegister::default());

    info!(
        "The nmi vector is 0x{:04X}",
        memory.force_read_u16(cpu::NMI_VECTOR)
    );
    info!(
        "The reset vector is 0x{:04X}",
        memory.force_read_u16(cpu::RESET_VECTOR)
    );
    info!(
        "The irq vector is 0x{:04X}",
        memory.force_read_u16(cpu::IRQ_VECTOR)
    );

    #[cfg(feature = "debugger")]
    let (cpu, builtin_debugger) = {
        match options.debugger {
            Some(debugger) => match debugger {
                DebuggerType::Builtin => {
                    info!("Starting builtin debugger");
                    let debugger = crate::debugger::start_builtin_debugger()?;
                    (Cpu::new_with_debugger(memory, debugger), true)
                }
                DebuggerType::Gdbstub { port } => {
                    info!("Starting gdbstub");
                    let debugger = crate::debugger::start_gdbstub(port)?;
                    (Cpu::new_with_debugger(memory, debugger), false)
                }
            },
            _ => (Cpu::new(memory), false),
        }
    };
    #[cfg(not(feature = "debugger"))]
    let cpu = Cpu::new(memory);

    let keyboard = Keyboard::new(
        if options.physical_keyboard {
            KeyboardEmulation::Physical
        } else {
            KeyboardEmulation::Logical
        },
        key_state,
    );

    #[cfg(feature = "gamepad")]
    let gamepad_state = {
        info!("Initializing gamepad support");
        let gilrs = match gilrs::Gilrs::new() {
            Ok(gilrs) => gilrs,
            Err(e) => match e {
                gilrs::Error::NotImplemented(dummy) => {
                    log::warn!(
                        "Gamepad support not implemented for the current platform, using dummy"
                    );
                    dummy
                }
                _ => {
                    log::error!("Could not initialize gamepad support: {e}");
                    return Err(e.into());
                }
            },
        };
        GamepadState {
            gilrs,
            gamepad_1: None,
            gamepad_2: None,
        }
    };

    let mut app = App {
        render_state: None,
        emulator_state: EmulatorState {
            cpu,
            #[cfg(feature = "debugger")]
            builtin_debugger,
            keyboard,
            palette: options.palette,
            fast: options.fast,
        },
        frontend_state: FrontendState {
            last_frame_start: Instant::now(),
            input: WinitInputHelper::new(),
            #[cfg(feature = "gamepad")]
            gamepad_state,
        },
    };

    info!("Starting event loop");
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    event_loop.run_app(&mut app)?;
    Ok(())
}

pub(crate) struct App<M> {
    render_state: Option<RenderState>,
    emulator_state: EmulatorState<M>,
    frontend_state: FrontendState,
}

#[cfg(feature = "gamepad")]
pub(crate) struct GamepadState {
    pub gilrs: gilrs::Gilrs,
    pub gamepad_1: Option<gilrs::GamepadId>,
    pub gamepad_2: Option<gilrs::GamepadId>,
}

#[cfg(feature = "debugger")]
struct ImguiState {
    ui_state: crate::debugger::DebuggerUiState,
    platform: imgui_winit_support::WinitPlatform,
    renderer: imgui_wgpu::Renderer,
    imgui: imgui::Context,
}

struct RenderState {
    pixels: Pixels<'static>,
    window: Arc<Window>,
    #[cfg(feature = "debugger")]
    imgui_state: Option<ImguiState>,
}

pub(crate) struct EmulatorState<M> {
    pub cpu: Cpu<M>,
    #[cfg(feature = "debugger")]
    builtin_debugger: bool,
    pub keyboard: Keyboard,
    pub palette: [Color; 16],
    pub fast: bool,
}

struct FrontendState {
    last_frame_start: Instant,
    input: WinitInputHelper,
    #[cfg(feature = "gamepad")]
    gamepad_state: GamepadState,
}

impl<M: Memory> ApplicationHandler for App<M> {
    fn new_events(&mut self, _: &ActiveEventLoop, _: StartCause) {
        self.frontend_state.input.step();
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window = Arc::new(
            event_loop
                .create_window(
                    Window::default_attributes()
                        .with_title("Cody")
                        .with_min_inner_size(LogicalSize::new(WIDTH, HEIGHT)),
                )
                .expect("window created"),
        );
        let mut pixels = {
            let window_size = window.inner_size();
            let surface_texture =
                SurfaceTexture::new(window_size.width, window_size.height, Arc::clone(&window));
            Pixels::new(WIDTH, HEIGHT, surface_texture).expect("pixels framebuffer created")
        };
        pixels.set_scaling_mode(ScalingMode::Fill);

        #[cfg(feature = "debugger")]
        if self.emulator_state.builtin_debugger {
            let mut imgui = imgui::Context::create();
            imgui.set_ini_filename(None);
            imgui.set_log_filename(None);
            let mut platform = imgui_winit_support::WinitPlatform::new(&mut imgui);
            platform.attach_window(
                imgui.io_mut(),
                &window,
                imgui_winit_support::HiDpiMode::Default,
            );

            let renderer_config = imgui_wgpu::RendererConfig {
                texture_format: pixels.surface_texture_format(),
                ..imgui_wgpu::RendererConfig::new()
            };
            let mut renderer = imgui_wgpu::Renderer::new(
                &mut imgui,
                pixels.device(),
                pixels.queue(),
                renderer_config,
            );

            let character_texture = imgui_wgpu::Texture::new(
                pixels.device(),
                &renderer,
                imgui_wgpu::TextureConfig {
                    size: pixels::wgpu::Extent3d {
                        width: 8,
                        height: 8,
                        ..Default::default()
                    },
                    label: Some("debugger-character"),
                    format: Some(pixels::wgpu::TextureFormat::Rgba8Unorm),
                    sampler_desc: pixels::wgpu::SamplerDescriptor {
                        ..Default::default()
                    },
                    ..Default::default()
                },
            );

            let sprite_texture = imgui_wgpu::Texture::new(
                pixels.device(),
                &renderer,
                imgui_wgpu::TextureConfig {
                    size: pixels::wgpu::Extent3d {
                        width: 24,
                        height: 21,
                        ..Default::default()
                    },
                    label: Some("debugger-sprite"),
                    format: Some(pixels::wgpu::TextureFormat::Rgba8Unorm),
                    sampler_desc: pixels::wgpu::SamplerDescriptor {
                        ..Default::default()
                    },
                    ..Default::default()
                },
            );

            self.render_state = Some(RenderState {
                window,
                pixels,
                imgui_state: Some(ImguiState {
                    ui_state: crate::debugger::DebuggerUiState::new(
                        renderer.textures.insert(character_texture),
                        renderer.textures.insert(sprite_texture),
                    ),
                    platform,
                    renderer,
                    imgui,
                }),
            });
        } else {
            self.render_state = Some(RenderState {
                window,
                pixels,
                imgui_state: None,
            });
        }
        #[cfg(not(feature = "debugger"))]
        {
            self.state = Some(RenderState { window, pixels });
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, window_id: WindowId, event: WindowEvent) {
        let Some(render_state) = &mut self.render_state else {
            return;
        };

        #[cfg(feature = "debugger")]
        if let Some(imgui_state) = &mut render_state.imgui_state {
            imgui_state.platform.handle_event(
                imgui_state.imgui.io_mut(),
                &render_state.window,
                &winit::event::Event::<()>::WindowEvent {
                    window_id,
                    event: event.clone(),
                },
            );
            if matches!(
                event,
                WindowEvent::KeyboardInput { .. } | WindowEvent::ModifiersChanged { .. }
            ) && imgui_state.imgui.io().want_capture_keyboard
            {
                return;
            }
        }

        if self.frontend_state.input.process_window_event(&event) {
            let raw_pixels = render_state.pixels.frame_mut();
            vid::render_pixels(
                &mut self.emulator_state,
                bytemuck::cast_slice_mut(raw_pixels),
            );

            #[cfg(feature = "debugger")]
            if let Some(imgui_state) = &mut render_state.imgui_state {
                let ui = imgui_state.imgui.frame();
                crate::debugger::render_debug_view(
                    ui,
                    &mut imgui_state.renderer,
                    &mut render_state.pixels,
                    &mut self.emulator_state,
                    &mut imgui_state.ui_state,
                );
                imgui_state
                    .platform
                    .prepare_render(ui, &render_state.window);
                let draw_data = imgui_state.imgui.render();
                render_state
                    .pixels
                    .render_with(|encoder, render_target, ctx| {
                        ctx.scaling_renderer.render(encoder, render_target);

                        let mut rpass =
                            encoder.begin_render_pass(&pixels::wgpu::RenderPassDescriptor {
                                label: None,
                                color_attachments: &[Some(
                                    pixels::wgpu::RenderPassColorAttachment {
                                        view: render_target,
                                        resolve_target: None,
                                        ops: pixels::wgpu::Operations {
                                            load: pixels::wgpu::LoadOp::Load,
                                            store: pixels::wgpu::StoreOp::Store,
                                        },
                                        depth_slice: None,
                                    },
                                )],
                                depth_stencil_attachment: None,
                                timestamp_writes: None,
                                occlusion_query_set: None,
                                multiview_mask: None,
                            });
                        imgui_state.renderer.render(
                            draw_data,
                            &ctx.queue,
                            &ctx.device,
                            &mut rpass,
                        )?;
                        Ok(())
                    })
                    .expect("render error");
            } else {
                render_state.pixels.render().expect("render error");
            }

            #[cfg(not(feature = "debugger"))]
            render_state.pixels.render().expect("render error");
        }

        if let Some(size) = self.frontend_state.input.window_resized()
            && size.width > 0
            && size.height > 0
        {
            render_state
                .pixels
                .resize_surface(size.width, size.height)
                .expect("framebuffer resized");
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, device_id: DeviceId, event: DeviceEvent) {
        let Some(state) = &mut self.render_state else {
            return;
        };

        #[cfg(feature = "debugger")]
        if let Some(imgui_state) = &mut state.imgui_state {
            imgui_state.platform.handle_event(
                imgui_state.imgui.io_mut(),
                &state.window,
                &winit::event::Event::<()>::DeviceEvent {
                    device_id,
                    event: event.clone(),
                },
            );
        }

        self.frontend_state.input.process_device_event(&event);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.frontend_state.input.end_step();

        if self.frontend_state.input.close_requested() || self.frontend_state.input.destroyed() {
            // Drop GPU/surface resources while the event loop is still alive.
            self.render_state = None;
            event_loop.exit();
            return;
        }

        #[cfg(feature = "gamepad")]
        {
            while let Some(gilrs::Event { id, event, .. }) =
                self.frontend_state.gamepad_state.gilrs.next_event()
            {
                let pad = self.frontend_state.gamepad_state.gilrs.gamepad(id);
                if event == gilrs::ev::EventType::Disconnected {
                    info!("Gamepad {} ({id}) disconnected", pad.name());
                } else if self.frontend_state.gamepad_state.gamepad_1.is_none() {
                    info!("Gamepad 1 {} ({id}) connected", pad.name());
                    self.frontend_state.gamepad_state.gamepad_1 = Some(id);
                } else if self.frontend_state.gamepad_state.gamepad_2.is_none() {
                    info!("Gamepad 2 {} ({id}) connected", pad.name());
                    self.frontend_state.gamepad_state.gamepad_2 = Some(id);
                }
            }

            self.frontend_state.gamepad_state.gilrs.inc();
        }

        self.emulator_state
            .keyboard
            .update(&self.frontend_state.input);
        #[cfg(feature = "gamepad")]
        self.emulator_state
            .keyboard
            .update_gamepad(&self.frontend_state.gamepad_state);

        let Some(state) = &mut self.render_state else {
            return;
        };

        const FPS: f64 = 60.0 / 1.001;
        const FRAME_NANOS: f64 = FPS / 1000000000.0;
        const FRAME_DURATION: Duration = Duration::from_nanos((1.0 / FRAME_NANOS) as u64);
        const _: () = assert!(FRAME_DURATION.as_nanos() > 0);

        let mut total_cycles = 0;
        let mut total_instructions = 0usize;
        let frame_time = if self.emulator_state.fast {
            while self.frontend_state.last_frame_start.elapsed() < FRAME_DURATION {
                let cycles = self.emulator_state.cpu.step_instruction();
                if !self.emulator_state.cpu.run {
                    // exit
                    self.render_state = None;
                    event_loop.exit();
                    return;
                }

                if cycles > 0 {
                    total_cycles += cycles as usize;
                    total_instructions += 1;
                }
            }
            let elapsed = self.frontend_state.last_frame_start.elapsed();

            #[cfg(feature = "debugger")]
            if let Some(imgui_state) = &mut state.imgui_state {
                imgui_state.imgui.io_mut().update_delta_time(elapsed);
            }

            self.frontend_state.last_frame_start = Instant::now();
            elapsed
        } else {
            // sleep to get to ~60 fps
            let elapsed = self.frontend_state.last_frame_start.elapsed();
            if elapsed < FRAME_DURATION {
                sleep(FRAME_DURATION - elapsed);
            }

            const CYCLE_FREQUENCY: f64 = 1000000.0;
            const CYCLE_FREQUENCY_NANOS: f64 = CYCLE_FREQUENCY / 1000000000.0;
            const CYCLE_DURATION: Duration =
                Duration::from_nanos((1.0 / CYCLE_FREQUENCY_NANOS) as u64);
            const _: () = assert!(CYCLE_DURATION.as_nanos() > 0);

            let now = Instant::now();
            let realtime_elapsed = now - self.frontend_state.last_frame_start;

            #[cfg(feature = "debugger")]
            if let Some(imgui_state) = &mut state.imgui_state {
                imgui_state
                    .imgui
                    .io_mut()
                    .update_delta_time(realtime_elapsed);
            }

            self.frontend_state.last_frame_start = now;
            let mut catchup = Duration::ZERO;
            while catchup < realtime_elapsed {
                let cycles = self.emulator_state.cpu.step_instruction();
                if !self.emulator_state.cpu.run {
                    // exit
                    self.render_state = None;
                    event_loop.exit();
                    return;
                }

                if cycles > 0 {
                    total_cycles += cycles as usize;
                    total_instructions += 1;
                    catchup += CYCLE_DURATION * cycles as u32;
                } else {
                    // cpu is paused
                    catchup += CYCLE_DURATION;
                }
            }

            realtime_elapsed
        };

        // print once per second if cpu is running
        static LAST_PRINT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        if LAST_PRINT
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .is_multiple_of(60)
            && total_cycles > 0
        {
            debug!(
                "frame time: {frame_time:?}, instructions: {total_instructions},  instructions/s: {:.0}, cycles: {total_cycles}, cycles/s: {:.0}",
                total_instructions as f64 / frame_time.as_secs_f64(),
                total_cycles as f64 / frame_time.as_secs_f64()
            );
        }

        #[cfg(feature = "debugger")]
        if let Some(imgui_state) = &mut state.imgui_state {
            imgui_state
                .platform
                .prepare_frame(imgui_state.imgui.io_mut(), &state.window)
                .expect("imgui prepare_frame");
        }

        state.window.request_redraw();
    }
}
