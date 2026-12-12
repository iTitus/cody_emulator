use std::{
    collections::HashSet,
    error::Error,
    net::{TcpListener, TcpStream},
    num::NonZeroUsize,
};

use log::{info, warn};

use crate::{
    assembler::disassemble,
    cpu::{Cpu, Status},
    frontend::EmulatorState,
    memory::Memory,
};

#[derive(Debug, Default, Copy, Clone, Eq, PartialEq)]
pub enum NextCpuAction {
    #[default]
    Resume,
    Pause,
    Step,
    Stop,
}

#[derive(Debug, Default)]
pub struct Debugger {
    gdb_connection: Option<GdbConnection>,
    pub next_action: NextCpuAction,
    pub breakpoints: HashSet<u16>,
    /// True if the cpu just hit a breakpoint, used to skip it when the cpu is resumed again.
    pub breakpoint_hit: bool,
}

#[derive(Debug)]
struct GdbConnection {
    tx: std::sync::mpsc::Sender<CpuToDebuggerMessage>,
    rx: std::sync::mpsc::Receiver<DebuggerToCpuMessage>,
}

#[derive(Debug, Clone)]
pub enum DebuggerToCpuMessage {
    ReadRegisters,
    WriteRegisters(Registers),
    ReadMemory { start_address: u16, amount: usize },
    WriteMemory { start_address: u16, data: Box<[u8]> },
    SetNextAction(NextCpuAction),
    AddBreakpoint(u16),
    RemoveBreakpoint(u16),
}

#[derive(Debug, Clone)]
pub enum CpuToDebuggerMessage {
    Registers(Registers),
    Memory(Box<[u8]>),
    Stopped,
    Stepped,
    BreakpointHit,
}

pub fn start_builtin_debugger() -> Result<Debugger, Box<dyn Error>> {
    Ok(Debugger {
        next_action: NextCpuAction::Pause,
        ..Debugger::default()
    })
}

pub fn start_gdbstub(port: u16) -> Result<Debugger, Box<dyn Error>> {
    let (tx1, rx1) = std::sync::mpsc::channel::<CpuToDebuggerMessage>();
    let (tx2, rx2) = std::sync::mpsc::channel::<DebuggerToCpuMessage>();
    let debugger = Debugger {
        gdb_connection: Some(GdbConnection { tx: tx1, rx: rx2 }),
        next_action: NextCpuAction::Pause,
        ..Debugger::default()
    };
    let mut target = Target { tx: tx2, rx: rx1 };
    std::thread::spawn(move || {
        while let Ok(conn) = wait_for_tcp(port) {
            let connection: Box<dyn gdbstub::conn::ConnectionExt<Error = std::io::Error>> =
                Box::new(conn);
            let gdb = gdbstub::stub::GdbStub::new(connection);
            let result = gdb.run_blocking::<GdbEventLoop>(&mut target);
            info!("debugger disconnected: {result:?}");
        }
    });

    Ok(debugger)
}

fn wait_for_tcp(port: u16) -> Result<TcpStream, Box<dyn Error>> {
    let sock = TcpListener::bind(("0.0.0.0", port))?;
    info!("Waiting for a GDB connection on {}...", sock.local_addr()?);

    let (stream, addr) = sock.accept()?;
    info!("Debugger connected from {addr}");

    Ok(stream)
}

#[derive(Debug)]
pub(crate) struct DebuggerUiState {
    memory_view_selected: Vec<bool>,
    memory_view_start: u16,
    memory_view_end: u16,
    character_view_index_override: bool,
    character_view_index: u8,
    character_view_pos_override: bool,
    character_view_pos: [u8; 2],
    character_view_color_index_overrides: [bool; 2],
    character_view_color_indices: [u8; 4],
    character_texture_id: imgui::TextureId,
    sprite_view_index: u8,
    sprite_bank_index_override: bool,
    sprite_bank_index: u8,
    sprite_view_pos_override: bool,
    sprite_view_pos: [u8; 2],
    sprite_view_color_index_overrides: [bool; 2],
    sprite_view_color_indices: [u8; 3],
    sprite_texture_id: imgui::TextureId,
}

impl DebuggerUiState {
    pub fn new(
        character_texture_id: imgui::TextureId,
        sprite_texture_id: imgui::TextureId,
    ) -> Self {
        Self {
            memory_view_selected: vec![],
            memory_view_start: 0x0000,
            memory_view_end: 0x00FF,
            character_view_index_override: true,
            character_view_index: 0,
            character_view_pos_override: true,
            character_view_pos: [0; 2],
            character_view_color_index_overrides: [false; 2],
            character_view_color_indices: [0, 1, 0, 0],
            character_texture_id,
            sprite_view_index: 0,
            sprite_bank_index_override: false,
            sprite_bank_index: 0,
            sprite_view_pos_override: false,
            sprite_view_pos: [0; 2],
            sprite_view_color_index_overrides: [false; 2],
            sprite_view_color_indices: [0, 0, 0],
            sprite_texture_id,
        }
    }
}

pub(crate) fn render_debug_view<M: Memory>(
    ui: &mut imgui::Ui,
    renderer: &mut imgui_wgpu::Renderer,
    pixels: &mut pixels::Pixels<'static>,
    emulator_state: &mut EmulatorState<M>,
    state: &mut DebuggerUiState,
) {
    render_debug_view_impl(ui, renderer, pixels, emulator_state, state)
        .expect("builtin debugger ui error");
}

fn render_debug_view_impl<M: Memory>(
    ui: &mut imgui::Ui,
    renderer: &mut imgui_wgpu::Renderer,
    pixels: &mut pixels::Pixels<'static>,
    emulator_state: &mut EmulatorState<M>,
    state: &mut DebuggerUiState,
) -> Result<(), Box<dyn Error>> {
    ui.window("Debugger")
        .position([1.0, 1.0], imgui::Condition::FirstUseEver)
        .size_constraints([375.0, 0.0], [1000.0, 1000.0])
        .size([375.0, 300.0], imgui::Condition::FirstUseEver)
        .build(|| {
            let _id = ui.push_id("debugger");

            let cpu = &mut emulator_state.cpu;
            let a = cpu.debugger.next_action;
            let button_width = 64.0;
            ui.disabled(
                !(a == NextCpuAction::Pause || a == NextCpuAction::Resume),
                || {
                    if ui.button_with_size(
                        if a == NextCpuAction::Resume {
                            "Pause"
                        } else {
                            "Continue"
                        },
                        [button_width, 0.0],
                    ) {
                        cpu.debugger.next_action = if a == NextCpuAction::Resume {
                            NextCpuAction::Pause
                        } else {
                            NextCpuAction::Resume
                        };
                    }
                },
            );
            if ui.is_item_hovered_with_flags(imgui::ItemHoveredFlags::ALLOW_WHEN_DISABLED) {
                ui.tooltip_text(if a == NextCpuAction::Resume {
                    "Pause execution"
                } else {
                    "Continue execution"
                });
            }
            ui.same_line();
            ui.disabled(a != NextCpuAction::Pause, || {
                if ui.button_with_size("Step", [button_width, 0.0]) {
                    cpu.debugger.next_action = NextCpuAction::Step;
                }
            });
            if ui.is_item_hovered_with_flags(imgui::ItemHoveredFlags::ALLOW_WHEN_DISABLED) {
                ui.tooltip_text("Step one instruction");
            }
            ui.same_line();
            if ui.button_with_size("Dump", [button_width, 0.0]) {
                dump_memory(cpu);
            }
            if ui.is_item_hovered() {
                ui.tooltip_text("Dump full memory to file");
            }
            ui.same_line();
            ui.text_disabled("(?)");
            if ui.is_item_hovered() {
                ui.tooltip_text(
                    "Double-click to edit any value, <Return> to confirm in input fields",
                );
            }

            if ui.collapsing_header("Registers", imgui::TreeNodeFlags::DEFAULT_OPEN) {
                let _id = ui.push_id("registers");

                fn editable_register<T: imgui::internal::DataTypeKind>(
                    ui: &imgui::Ui,
                    name: &str,
                    value: &mut T,
                    value_str: &str,
                    format: &str,
                ) {
                    let _id = ui.push_id(name);
                    ui.selectable(format!("{name}: {value_str}"));
                    if ui.is_item_hovered() && ui.is_mouse_double_clicked(imgui::MouseButton::Left)
                    {
                        ui.open_popup("edit-reg");
                    }
                    let mut local_value = *value;
                    ui.popup("edit-reg", || {
                        ui.set_keyboard_focus_here();
                        if ui
                            .input_scalar(name, &mut local_value)
                            .display_format(format)
                            .enter_returns_true(true)
                            .build()
                        {
                            *value = local_value;
                            ui.close_current_popup();
                        }
                        if ui.is_key_pressed(imgui::Key::Escape) {
                            ui.close_current_popup();
                        }
                    });
                }

                let value_str = format!("0x{:02X}", cpu.a);
                editable_register(ui, "A", &mut cpu.a, &value_str, "%02X");

                let value_str = format!("0x{:02X}", cpu.x);
                editable_register(ui, "X", &mut cpu.x, &value_str, "%02X");

                let value_str = format!("0x{:02X}", cpu.y);
                editable_register(ui, "Y", &mut cpu.y, &value_str, "%02X");

                let value_str = format!("0x{:02X}", cpu.s);
                editable_register(ui, "S", &mut cpu.s, &value_str, "%02X");

                {
                    let _id = ui.push_id("P");
                    ui.selectable(format!(
                        "P: {}{}{}{}{}{}{}{}",
                        if cpu.p.carry() { 'C' } else { '_' },
                        if cpu.p.zero() { 'Z' } else { '_' },
                        if cpu.p.irqb_disable() { 'I' } else { '_' },
                        if cpu.p.decimal_mode() { 'D' } else { '_' },
                        '_', // BRK
                        '_', // unused
                        if cpu.p.overflow() { 'V' } else { '_' },
                        if cpu.p.negative() { 'N' } else { '_' },
                    ));
                    if ui.is_item_hovered() && ui.is_mouse_double_clicked(imgui::MouseButton::Left)
                    {
                        ui.open_popup("edit-reg");
                    }
                    ui.popup("edit-reg", || {
                        let mut local_p: u8 = cpu.p.into_bits() | 0b0011_0000;
                        let mut sync = false;
                        if ui.checkbox_flags("C", &mut local_p, 0x01) {
                            sync = true;
                        }
                        if ui.checkbox_flags("Z", &mut local_p, 0x02) {
                            sync = true;
                        }
                        if ui.checkbox_flags("I", &mut local_p, 0x04) {
                            sync = true;
                        }
                        if ui.checkbox_flags("D", &mut local_p, 0x08) {
                            sync = true;
                        }
                        if ui.checkbox_flags("V", &mut local_p, 0x40) {
                            sync = true;
                        }
                        if ui.checkbox_flags("N", &mut local_p, 0x80) {
                            sync = true;
                        }
                        if sync {
                            cpu.p = Status::from_bits(local_p | 0b0011_0000);
                        }
                        if ui.is_key_pressed(imgui::Key::Escape) {
                            ui.close_current_popup();
                        }
                    });
                }

                let value_str = format!("0x{:04X}", cpu.pc);
                editable_register(ui, "PC", &mut cpu.pc, &value_str, "%04X");

                ui.selectable(format!("Cycles: {}", cpu.cycle));
            }

            if ui.collapsing_header("Memory", imgui::TreeNodeFlags::empty()) {
                let _id = ui.push_id("memory");

                let mut start = state.memory_view_start;
                if ui
                    .input_scalar("Start", &mut start)
                    .display_format("%04X")
                    .build()
                {
                    state.memory_view_start = start;
                    state.memory_view_selected = vec![];
                }
                let mut end = state.memory_view_end;
                if ui
                    .input_scalar("End", &mut end)
                    .display_format("%04X")
                    .build()
                {
                    state.memory_view_end = end;
                    state.memory_view_selected = vec![];
                }

                let len = (state.memory_view_end as usize)
                    .checked_sub(state.memory_view_start as usize)
                    .map(|x| x + 1)
                    .unwrap_or_default();
                if state.memory_view_selected.len() != len {
                    state.memory_view_selected = vec![false; len];
                }

                let mut memory = vec![0; len];
                for i in 0..len as u16 {
                    memory[i as usize] = cpu.memory.force_read_u8(state.memory_view_start + i);
                }

                if let Some(_tab_bar) = ui.tab_bar("tab-bar") {
                    if let Some(_tab) = ui.tab_item("Hex Editor") {
                        let first_mem_line = (state.memory_view_start & !0xF) >> 4;
                        let last_mem_line = (state.memory_view_end & !0xF) >> 4;
                        let total_rows = 1 + last_mem_line
                            .checked_sub(first_mem_line)
                            .map(|x| x + 1)
                            .unwrap_or_default()
                            .min(16);

                        if let Some(_t) = ui.begin_table_header_with_sizing(
                            "memory-view",
                            std::array::from_fn::<_, 17, _>(|i| {
                                if i == 0 {
                                    let mut col = imgui::TableColumnSetup::new(String::new());
                                    col.init_width_or_weight = 25.0;
                                    col
                                } else {
                                    let mut col =
                                        imgui::TableColumnSetup::new(format!("{:X}", i - 1));
                                    col.init_width_or_weight = 10.0;
                                    col
                                }
                            }),
                            imgui::TableFlags::SIZING_FIXED_FIT
                                | imgui::TableFlags::SCROLL_Y
                                | imgui::TableFlags::PRECISE_WIDTHS
                                | imgui::TableFlags::NO_KEEP_COLUMNS_VISIBLE
                                | imgui::TableFlags::NO_HOST_EXTEND_X,
                            [0.0, total_rows as f32 * ui.text_line_height_with_spacing()],
                            0.0,
                        ) {
                            ui.table_next_row();
                            let mut cur_row = state.memory_view_start >> 4;
                            ui.table_set_column_index(0);
                            ui.text(format!("{:04X}", state.memory_view_start & !0xF));
                            for addr in state.memory_view_start..=state.memory_view_end {
                                let _id = ui.push_id_usize(addr as usize);

                                let row = addr >> 4;
                                if row != cur_row {
                                    ui.table_next_row();
                                    cur_row += 1;

                                    ui.table_set_column_index(0);
                                    ui.text(format!("{:04X}", addr & !0xF));
                                }
                                ui.table_set_column_index((addr & 0xF) as usize + 1);

                                // color memory of current pc and breakpoints
                                let _ct = if addr == cpu.pc {
                                    Some(ui.push_style_color(
                                        imgui::StyleColor::Text,
                                        [0.0, 1.0, 1.0, 1.0],
                                    ))
                                } else if cpu.debugger.breakpoints.contains(&addr) {
                                    Some(ui.push_style_color(
                                        imgui::StyleColor::Text,
                                        [1.0, 0.0, 0.0, 1.0],
                                    ))
                                } else {
                                    None
                                };

                                let idx = (addr - state.memory_view_start) as usize;
                                let value = memory[idx];
                                if ui
                                    .selectable_config(format!("{value:02X}"))
                                    .selected(state.memory_view_selected[idx])
                                    .build()
                                {
                                    // broken
                                }

                                drop(_ct); // reset color

                                if ui.is_item_hovered()
                                    && ui.is_mouse_double_clicked(imgui::MouseButton::Left)
                                {
                                    ui.open_popup("edit-mem");
                                } else if ui.is_item_clicked() {
                                    // workaround for selectable being broken
                                    if state.memory_view_selected[idx] {
                                        if ui.io().key_ctrl {
                                            state.memory_view_selected[idx] = false;
                                        } else {
                                            state.memory_view_selected.fill(false);
                                        }
                                    } else {
                                        if !ui.io().key_ctrl {
                                            state.memory_view_selected.fill(false);
                                        }
                                        state.memory_view_selected[idx] = true;
                                    }
                                }
                                ui.popup("edit-mem", || {
                                    ui.set_keyboard_focus_here();

                                    let mut value = value;
                                    if ui
                                        .input_scalar(format!("{addr:04X}"), &mut value)
                                        .display_format("%02X")
                                        .enter_returns_true(true)
                                        .build()
                                    {
                                        cpu.memory.force_write_u8(addr, value);
                                        ui.close_current_popup();
                                    }
                                    if ui.is_key_pressed(imgui::Key::Escape) {
                                        ui.close_current_popup();
                                    }
                                });
                            }
                        }
                    }

                    if let Some(_tab) = ui.tab_item("Disassembler") {
                        let dis = disassemble(state.memory_view_start, &memory);
                        ui.child_window("disassembly")
                            .size([0.0, dis.len().min(16) as f32 * ui.text_line_height()])
                            .always_vertical_scrollbar(true)
                            .build(|| {
                                if ui.button("Jump to PC") {
                                    state.memory_view_start = cpu.pc;
                                    state.memory_view_end =
                                        state.memory_view_start.saturating_add(0x0100);
                                }
                                ui.same_line();
                                ui.text_disabled("(?)");
                                if ui.is_item_hovered() {
                                    ui.tooltip_text(
                                        "Double-click an instruction to add or remove breakpoint",
                                    );
                                }

                                for (i, d) in dis.iter().enumerate() {
                                    let _id = ui.push_id_usize(i);

                                    // color memory of current pc and breakpoints
                                    let _ct = if d.offset == cpu.pc {
                                        Some(ui.push_style_color(
                                            imgui::StyleColor::Text,
                                            [0.0, 1.0, 1.0, 1.0],
                                        ))
                                    } else if cpu.debugger.breakpoints.contains(&d.offset) {
                                        Some(ui.push_style_color(
                                            imgui::StyleColor::Text,
                                            [1.0, 0.0, 0.0, 1.0],
                                        ))
                                    } else {
                                        None
                                    };

                                    ui.selectable_config(format!("{d}"))
                                        .flags(imgui::SelectableFlags::ALLOW_ITEM_OVERLAP)
                                        .build();

                                    drop(_ct); // reset color

                                    if ui.is_item_hovered()
                                        && ui.is_mouse_double_clicked(imgui::MouseButton::Left)
                                        && !cpu.debugger.breakpoints.remove(&d.offset)
                                    {
                                        cpu.debugger.breakpoints.insert(d.offset);
                                    }
                                }
                            });
                    }
                }
            }

            if ui.collapsing_header("Breakpoints", imgui::TreeNodeFlags::empty()) {
                let _id = ui.push_id("breakpoints");

                let mut new_bp_buf = String::new();
                if ui
                    .input_text("Add", &mut new_bp_buf)
                    .chars_hexadecimal(true)
                    .enter_returns_true(true)
                    .build()
                    && let Ok(new_bp) = u16::from_str_radix(&new_bp_buf, 16)
                {
                    new_bp_buf.clear(); // new_bp_buf is not preserved anyway so this does not matter
                    cpu.debugger.breakpoints.insert(new_bp);
                }

                let mut bps: Vec<_> = cpu.debugger.breakpoints.iter().copied().collect();
                bps.sort();
                ui.child_window("breakpoint-list")
                    .size([0.0, bps.len().min(8) as f32 * ui.text_line_height()])
                    .always_vertical_scrollbar(true)
                    .build(|| {
                        for bp in bps {
                            let _id = ui.push_id_usize(bp as usize);

                            // color memory of current pc and breakpoints
                            let _ct = if bp == cpu.pc {
                                Some(ui.push_style_color(
                                    imgui::StyleColor::Text,
                                    [0.0, 1.0, 1.0, 1.0],
                                ))
                            } else {
                                None
                            };

                            ui.selectable_config(format!("0x{bp:04X}"))
                                .flags(imgui::SelectableFlags::ALLOW_ITEM_OVERLAP)
                                .build();

                            drop(_ct); // reset color

                            ui.same_line();
                            if ui.small_button("Delete") {
                                cpu.debugger.breakpoints.remove(&bp);
                            }
                        }
                    });
            }

            if ui.collapsing_header("Tile/Sprite Viewer", imgui::TreeNodeFlags::empty()) {
                let _id = ui.push_id("tile-sprite-viewer");
                if let Some(_tab_bar) = ui.tab_bar("tab-bar") {
                    if let Some(_tab) = ui.tab_item("Character") {
                        let _id = ui.push_id("character");

                        ui.checkbox(
                            "##toggle-character-index",
                            &mut state.character_view_index_override,
                        );
                        if ui.is_item_hovered() {
                            ui.tooltip_text("Character index override enabled");
                        }
                        ui.same_line();
                        let [w, _] = ui.content_region_avail();
                        let full = w * 3.0 / 4.0;
                        ui.set_next_item_width(full);
                        ui.slider_config("Index", 0, 255)
                            .flags(imgui::SliderFlags::ALWAYS_CLAMP)
                            .build(&mut state.character_view_index);
                        if ui.is_item_hovered() {
                            ui.tooltip_text("Character index");
                        }

                        ui.checkbox(
                            "##toggle-screen-pos",
                            &mut state.character_view_pos_override,
                        );
                        if ui.is_item_hovered() {
                            ui.tooltip_text("Screen position override enabled");
                        }
                        ui.same_line();
                        let [w, _] = ui.content_region_avail();
                        let midpoint = ui.cursor_pos()[0] + w / 2.0;
                        let half = w * 3.0 / 8.0;
                        ui.set_next_item_width(half);
                        ui.slider_config("X", 0, 39)
                            .flags(imgui::SliderFlags::ALWAYS_CLAMP)
                            .build(&mut state.character_view_pos[0]);
                        if ui.is_item_hovered() {
                            ui.tooltip_text("Screen X position");
                        }
                        ui.same_line_with_pos(midpoint);
                        ui.set_next_item_width(half);
                        ui.slider_config("Y", 0, 24)
                            .flags(imgui::SliderFlags::ALWAYS_CLAMP)
                            .build(&mut state.character_view_pos[1]);
                        if ui.is_item_hovered() {
                            ui.tooltip_text("Screen Y position");
                        }

                        ui.checkbox(
                            "##toggle-local-color-index",
                            &mut state.character_view_color_index_overrides[0],
                        );
                        if ui.is_item_hovered() {
                            ui.tooltip_text("Local Color index override enabled");
                        }
                        ui.same_line();
                        let [w, _] = ui.content_region_avail();
                        let midpoint = ui.cursor_pos()[0] + w / 2.0;
                        let half = w * 3.0 / 8.0;
                        ui.set_next_item_width(half);
                        ui.slider_config("C1##local-color-1-slider", 0, 15)
                            .flags(imgui::SliderFlags::ALWAYS_CLAMP)
                            .build(&mut state.character_view_color_indices[0]);
                        if ui.is_item_hovered() {
                            ui.tooltip(|| {
                                ui.color_button(
                                    "local-color-1-tooltip-color",
                                    emulator_state.palette
                                        [(state.character_view_color_indices[0] % 16) as usize]
                                        .to_floats_with_alpha(),
                                );
                                ui.same_line();
                                ui.text("Local Color 1");
                            });
                        }
                        ui.same_line_with_pos(midpoint);
                        ui.set_next_item_width(half);
                        ui.slider_config("C2##local-color-2-slider", 0, 15)
                            .flags(imgui::SliderFlags::ALWAYS_CLAMP)
                            .build(&mut state.character_view_color_indices[1]);
                        if ui.is_item_hovered() {
                            ui.tooltip(|| {
                                ui.color_button(
                                    "local-color-2-tooltip-color",
                                    emulator_state.palette
                                        [(state.character_view_color_indices[1] % 16) as usize]
                                        .to_floats_with_alpha(),
                                );
                                ui.same_line();
                                ui.text("Local Color 2");
                            });
                        }

                        ui.checkbox(
                            "##toggle-global-color-index",
                            &mut state.character_view_color_index_overrides[1],
                        );
                        if ui.is_item_hovered() {
                            ui.tooltip_text("Global Color index override enabled");
                        }
                        ui.same_line();
                        let [w, _] = ui.content_region_avail();
                        let midpoint = ui.cursor_pos()[0] + w / 2.0;
                        let half = w * 3.0 / 8.0;
                        ui.set_next_item_width(half);
                        ui.slider_config("C3##global-color-1-slider", 0, 15)
                            .flags(imgui::SliderFlags::ALWAYS_CLAMP)
                            .build(&mut state.character_view_color_indices[2]);
                        if ui.is_item_hovered() {
                            ui.tooltip(|| {
                                ui.color_button(
                                    "global-color-1-tooltip-color",
                                    emulator_state.palette
                                        [(state.character_view_color_indices[2] % 16) as usize]
                                        .to_floats_with_alpha(),
                                );
                                ui.same_line();
                                ui.text("Global Color 1");
                            });
                        }
                        ui.same_line_with_pos(midpoint);
                        ui.set_next_item_width(half);
                        ui.slider_config("C4##global-color-1-slider", 0, 15)
                            .flags(imgui::SliderFlags::ALWAYS_CLAMP)
                            .build(&mut state.character_view_color_indices[3]);
                        if ui.is_item_hovered() {
                            ui.tooltip(|| {
                                ui.color_button(
                                    "global-color-1-tooltip-color",
                                    emulator_state.palette
                                        [(state.character_view_color_indices[3] % 16) as usize]
                                        .to_floats_with_alpha(),
                                );
                                ui.same_line();
                                ui.text("Global Color 2");
                            });
                        }

                        if let Some(texture) = renderer.textures.get(state.character_texture_id) {
                            let mut data =
                                vec![0; 4 * texture.width() as usize * texture.height() as usize];
                            crate::device::vid::render_character(
                                emulator_state,
                                crate::device::vid::CharacterRenderData {
                                    screen_x: state
                                        .character_view_pos_override
                                        .then_some(state.character_view_pos[0]),
                                    screen_y: state
                                        .character_view_pos_override
                                        .then_some(state.character_view_pos[1]),
                                    character_index_override: state
                                        .character_view_index_override
                                        .then_some(state.character_view_index),
                                    local_color_1_index_override: state
                                        .character_view_color_index_overrides[0]
                                        .then_some(state.character_view_color_indices[0]),
                                    local_color_2_index_override: state
                                        .character_view_color_index_overrides[0]
                                        .then_some(state.character_view_color_indices[1]),
                                    global_color_1_index_override: state
                                        .character_view_color_index_overrides[1]
                                        .then_some(state.character_view_color_indices[2]),
                                    global_color_2_index_override: state
                                        .character_view_color_index_overrides[1]
                                        .then_some(state.character_view_color_indices[3]),
                                    ..Default::default()
                                },
                                bytemuck::cast_slice_mut(&mut data),
                            );
                            texture.write(pixels.queue(), &data, texture.width(), texture.height());
                            imgui::Image::new(
                                state.character_texture_id,
                                [
                                    200.0,
                                    (texture.height() as f32 / texture.width() as f32) * 200.0,
                                ],
                            )
                            .build(ui);
                        }
                    }

                    if let Some(_tab) = ui.tab_item("Sprite") {
                        let _id = ui.push_id("sprite");

                        let [w, _] = ui.content_region_avail();
                        let full = w * 3.0 / 4.0;
                        ui.set_next_item_width(full);
                        ui.slider_config("Index", 0, 7)
                            .flags(imgui::SliderFlags::ALWAYS_CLAMP)
                            .build(&mut state.sprite_view_index);

                        ui.checkbox(
                            "##toggle-sprite-bank",
                            &mut state.sprite_bank_index_override,
                        );
                        if ui.is_item_hovered() {
                            ui.tooltip_text("Sprite Bank override enabled");
                        }
                        ui.same_line();
                        let [w, _] = ui.content_region_avail();
                        let full = w * 3.0 / 4.0;
                        ui.set_next_item_width(full);
                        ui.slider_config("Bank", 0, 15)
                            .flags(imgui::SliderFlags::ALWAYS_CLAMP)
                            .build(&mut state.sprite_bank_index);

                        ui.checkbox(
                            "##toggle-local-sprite-color-index",
                            &mut state.sprite_view_color_index_overrides[0],
                        );
                        if ui.is_item_hovered() {
                            ui.tooltip_text("Local Sprite Color index override enabled");
                        }
                        ui.same_line();
                        let [w, _] = ui.content_region_avail();
                        let midpoint = ui.cursor_pos()[0] + w / 2.0;
                        let half = w * 3.0 / 8.0;
                        ui.set_next_item_width(half);
                        ui.slider_config("C1##local-sprite-color-1-slider", 0, 15)
                            .flags(imgui::SliderFlags::ALWAYS_CLAMP)
                            .build(&mut state.sprite_view_color_indices[0]);
                        if ui.is_item_hovered() {
                            ui.tooltip(|| {
                                ui.color_button(
                                    "local-sprite-color-1-tooltip-color",
                                    emulator_state.palette
                                        [(state.sprite_view_color_indices[0] % 16) as usize]
                                        .to_floats_with_alpha(),
                                );
                                ui.same_line();
                                ui.text("Local Sprite Color 1");
                            });
                        }
                        ui.same_line_with_pos(midpoint);
                        ui.set_next_item_width(half);
                        ui.slider_config("C2##local-sprite-color-2-slider", 0, 15)
                            .flags(imgui::SliderFlags::ALWAYS_CLAMP)
                            .build(&mut state.sprite_view_color_indices[1]);
                        if ui.is_item_hovered() {
                            ui.tooltip(|| {
                                ui.color_button(
                                    "local-sprite-color-2-tooltip-color",
                                    emulator_state.palette
                                        [(state.sprite_view_color_indices[1] % 16) as usize]
                                        .to_floats_with_alpha(),
                                );
                                ui.same_line();
                                ui.text("Local Sprite Color 2");
                            });
                        }

                        ui.checkbox(
                            "##toggle-global-sprite-color-index",
                            &mut state.sprite_view_color_index_overrides[1],
                        );
                        if ui.is_item_hovered() {
                            ui.tooltip_text("Global Sprite Color index override enabled");
                        }
                        ui.same_line();
                        let [w, _] = ui.content_region_avail();
                        let full = w * 3.0 / 4.0;
                        ui.set_next_item_width(full);
                        ui.slider_config("C3##global-sprite-color-slider", 0, 15)
                            .flags(imgui::SliderFlags::ALWAYS_CLAMP)
                            .build(&mut state.sprite_view_color_indices[2]);
                        if ui.is_item_hovered() {
                            ui.tooltip(|| {
                                ui.color_button(
                                    "global-sprite-color-tooltip-color",
                                    emulator_state.palette
                                        [(state.sprite_view_color_indices[2] % 16) as usize]
                                        .to_floats_with_alpha(),
                                );
                                ui.same_line();
                                ui.text("Global Sprite Color");
                            });
                        }

                        if let Some(texture) = renderer.textures.get(state.sprite_texture_id) {
                            let mut data =
                                vec![0; 4 * texture.width() as usize * texture.height() as usize];
                            crate::device::vid::render_sprite(
                                emulator_state,
                                crate::device::vid::SpriteRenderData {
                                    sprite_index: Some(state.sprite_view_index),
                                    sprite_bank_index_override: state
                                        .sprite_bank_index_override
                                        .then_some(state.sprite_bank_index),
                                    // row effects not implemented yet
                                    sprite_pos_x_override: state
                                        .sprite_view_pos_override
                                        .then_some(state.sprite_view_pos[0]),
                                    sprite_pos_y_override: state
                                        .sprite_view_pos_override
                                        .then_some(state.sprite_view_pos[1]),
                                    sprite_color_1_index_override: state
                                        .sprite_view_color_index_overrides[0]
                                        .then_some(state.sprite_view_color_indices[0]),
                                    sprite_color_2_index_override: state
                                        .sprite_view_color_index_overrides[0]
                                        .then_some(state.sprite_view_color_indices[1]),
                                    sprite_common_color_index_override: state
                                        .sprite_view_color_index_overrides[1]
                                        .then_some(state.sprite_view_color_indices[2]),
                                    ..Default::default()
                                },
                                bytemuck::cast_slice_mut(&mut data),
                            );
                            texture.write(pixels.queue(), &data, texture.width(), texture.height());
                            imgui::Image::new(
                                state.sprite_texture_id,
                                [
                                    200.0,
                                    (texture.height() as f32 / texture.width() as f32) * 200.0,
                                ],
                            )
                            .build(ui);
                        }
                    }
                }
            }
        });
    Ok(())
}

fn dump_memory<M: Memory>(cpu: &mut Cpu<M>) {
    let mut memory = vec![0; 0x10000];
    for addr in 0..=0xFFFF {
        memory[addr as usize] = cpu.memory.force_read_u8(addr);
    }

    std::thread::spawn(move || {
        if let Some(target) = rfd::FileDialog::new()
            .set_title("Dump Cody Memory")
            .set_file_name("cody.bin")
            .add_filter("binary", &["bin"])
            .save_file()
            && target.file_name().is_some()
        {
            let tmp_file = std::mem::DropGuard::new(target.with_added_extension("tmp"), |p| {
                if let Err(e) = std::fs::remove_file(&p) {
                    warn!("Could not delete temp file {}: {e}", p.display());
                }
            });
            match std::fs::write(&*tmp_file, memory) {
                Ok(_) => match std::fs::rename(&*tmp_file, &target) {
                    Ok(_) => {
                        std::mem::DropGuard::dismiss(tmp_file);
                        info!("Successfully dumped memory to {}", target.display());
                    }
                    Err(e) => {
                        warn!("Could not write memory to {}: {e}", target.display());
                    }
                },
                Err(e) => {
                    warn!("Could not write memory to {}: {e}", tmp_file.display());
                }
            }
        }
    });
}

pub fn handle_debugger_pre<M: Memory>(cpu: &mut Cpu<M>) -> NextCpuAction {
    if !cpu.run {
        // TODO: what do to when cpu is stopped because of STP?
        return NextCpuAction::Stop;
    }

    match cpu.debugger.next_action {
        NextCpuAction::Resume
            if !cpu.debugger.breakpoint_hit && cpu.debugger.breakpoints.contains(&cpu.pc) =>
        {
            if let Some(gdb_connection) = &mut cpu.debugger.gdb_connection {
                let _ = gdb_connection.tx.send(CpuToDebuggerMessage::BreakpointHit);
            }
            cpu.debugger.next_action = NextCpuAction::Pause;
            cpu.debugger.breakpoint_hit = true;
        }
        _ => {}
    }

    if let Some(gdb_connection) = &mut cpu.debugger.gdb_connection {
        while let Ok(m) = gdb_connection.rx.try_recv() {
            match m {
                DebuggerToCpuMessage::ReadRegisters => {
                    let _ = gdb_connection
                        .tx
                        .send(CpuToDebuggerMessage::Registers(Registers {
                            a: cpu.a,
                            x: cpu.x,
                            y: cpu.y,
                            s: cpu.s,
                            p: cpu.p.into_bits() | 0b0011_0000,
                            pc: cpu.pc,
                        }));
                }
                DebuggerToCpuMessage::WriteRegisters(registers) => {
                    cpu.a = registers.a;
                    cpu.x = registers.x;
                    cpu.y = registers.y;
                    cpu.s = registers.s;
                    cpu.p = Status::from_bits(registers.p | 0b0011_0000);
                    cpu.pc = registers.pc;
                }
                DebuggerToCpuMessage::ReadMemory {
                    start_address,
                    amount,
                } => {
                    let mut data = vec![];
                    for n in 0..amount {
                        let Some(target) =
                            n.try_into().ok().and_then(|n| start_address.checked_add(n))
                        else {
                            break;
                        };
                        data.push(cpu.memory.force_read_u8(target));
                    }
                    let _ = gdb_connection
                        .tx
                        .send(CpuToDebuggerMessage::Memory(data.into_boxed_slice()));
                }
                DebuggerToCpuMessage::WriteMemory {
                    start_address,
                    data,
                } => {
                    for (n, &value) in data.iter().enumerate() {
                        let Some(target) =
                            n.try_into().ok().and_then(|n| start_address.checked_add(n))
                        else {
                            break;
                        };
                        cpu.memory.force_write_u8(target, value);
                    }
                }
                DebuggerToCpuMessage::SetNextAction(next_action) => {
                    cpu.debugger.next_action = next_action;
                    if next_action == NextCpuAction::Stop {
                        let _ = gdb_connection.tx.send(CpuToDebuggerMessage::Stopped);
                    }
                }
                DebuggerToCpuMessage::AddBreakpoint(address) => {
                    cpu.debugger.breakpoints.insert(address);
                }
                DebuggerToCpuMessage::RemoveBreakpoint(address) => {
                    cpu.debugger.breakpoints.remove(&address);
                }
            }
        }
    }

    cpu.debugger.next_action
}

pub fn handle_debugger_post<M: Memory>(cpu: &mut Cpu<M>) {
    if !cpu.run {
        return;
    }

    match cpu.debugger.next_action {
        NextCpuAction::Resume => {
            cpu.debugger.breakpoint_hit = false;
        }
        NextCpuAction::Step => {
            if let Some(gdb_connection) = &mut cpu.debugger.gdb_connection {
                let _ = gdb_connection.tx.send(CpuToDebuggerMessage::Stepped);
            }
            cpu.debugger.next_action = NextCpuAction::Pause;
            cpu.debugger.breakpoint_hit = false;
        }
        _ => {}
    }
}

enum GdbEventLoop {}

impl gdbstub::stub::run_blocking::BlockingEventLoop for GdbEventLoop {
    type Target = Target;
    type Connection = Box<dyn gdbstub::conn::ConnectionExt<Error = std::io::Error>>;
    type StopReason = gdbstub::stub::SingleThreadStopReason<u16>;

    fn wait_for_stop_reason(
        target: &mut Self::Target,
        conn: &mut Self::Connection,
    ) -> Result<
        gdbstub::stub::run_blocking::Event<Self::StopReason>,
        gdbstub::stub::run_blocking::WaitForStopReasonError<
            <Self::Target as gdbstub::target::Target>::Error,
            <Self::Connection as gdbstub::conn::Connection>::Error,
        >,
    > {
        loop {
            match target.rx.try_recv() {
                Ok(message) => match message {
                    CpuToDebuggerMessage::Stopped => {
                        return Ok(gdbstub::stub::run_blocking::Event::TargetStopped(
                            gdbstub::stub::SingleThreadStopReason::Terminated(
                                gdbstub::common::Signal::SIGSTOP,
                            ),
                        ));
                    }
                    CpuToDebuggerMessage::Stepped => {
                        return Ok(gdbstub::stub::run_blocking::Event::TargetStopped(
                            gdbstub::stub::SingleThreadStopReason::DoneStep,
                        ));
                    }
                    CpuToDebuggerMessage::BreakpointHit => {
                        return Ok(gdbstub::stub::run_blocking::Event::TargetStopped(
                            gdbstub::stub::SingleThreadStopReason::SwBreak(()),
                        ));
                    }
                    _ => {
                        return Err(gdbstub::stub::run_blocking::WaitForStopReasonError::Target(
                            FatalError::UnexpectedMessage,
                        ));
                    }
                },
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    return Err(gdbstub::stub::run_blocking::WaitForStopReasonError::Target(
                        FatalError::ConnectionLost,
                    ));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            if conn
                .peek()
                .map_err(gdbstub::stub::run_blocking::WaitForStopReasonError::Connection)?
                .is_some()
            {
                let byte = conn
                    .read()
                    .map_err(gdbstub::stub::run_blocking::WaitForStopReasonError::Connection)?;
                return Ok(gdbstub::stub::run_blocking::Event::IncomingData(byte));
            }
            // std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn on_interrupt(
        target: &mut Self::Target,
    ) -> Result<Option<Self::StopReason>, <Self::Target as gdbstub::target::Target>::Error> {
        target
            .tx
            .send(DebuggerToCpuMessage::SetNextAction(NextCpuAction::Stop))
            .map_err(|_| FatalError::ConnectionLost)?;
        let CpuToDebuggerMessage::Stopped =
            target.rx.recv().map_err(|_| FatalError::ConnectionLost)?
        else {
            return Err(FatalError::UnexpectedMessage);
        };
        Ok(Some(gdbstub::stub::BaseStopReason::Signal(
            gdbstub::common::Signal::SIGINT,
        )))
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum FatalError {
    ConnectionLost,
    UnexpectedMessage,
    UnsupportedOperation,
}

pub struct Target {
    tx: std::sync::mpsc::Sender<DebuggerToCpuMessage>,
    rx: std::sync::mpsc::Receiver<CpuToDebuggerMessage>,
}

impl gdbstub::target::Target for Target {
    type Arch = Arch65C02;
    type Error = FatalError;

    #[inline(always)]
    fn base_ops(&mut self) -> gdbstub::target::ext::base::BaseOps<'_, Self::Arch, Self::Error> {
        gdbstub::target::ext::base::BaseOps::SingleThread(self)
    }

    #[inline(always)]
    fn support_breakpoints(
        &mut self,
    ) -> Option<gdbstub::target::ext::breakpoints::BreakpointsOps<'_, Self>> {
        Some(self)
    }
}

impl gdbstub::target::ext::base::singlethread::SingleThreadBase for Target {
    fn read_registers(
        &mut self,
        regs: &mut <Self::Arch as gdbstub::arch::Arch>::Registers,
    ) -> gdbstub::target::TargetResult<(), Self> {
        self.tx
            .send(DebuggerToCpuMessage::ReadRegisters)
            .map_err(|_| gdbstub::target::TargetError::Fatal(FatalError::ConnectionLost))?;
        let CpuToDebuggerMessage::Registers(cpu_regs) = self
            .rx
            .recv()
            .map_err(|_| gdbstub::target::TargetError::Fatal(FatalError::ConnectionLost))?
        else {
            return Err(gdbstub::target::TargetError::Fatal(
                FatalError::UnexpectedMessage,
            ));
        };
        *regs = cpu_regs;
        Ok(())
    }

    fn write_registers(
        &mut self,
        regs: &<Self::Arch as gdbstub::arch::Arch>::Registers,
    ) -> gdbstub::target::TargetResult<(), Self> {
        self.tx
            .send(DebuggerToCpuMessage::WriteRegisters(*regs))
            .map_err(|_| gdbstub::target::TargetError::Fatal(FatalError::ConnectionLost))?;
        Ok(())
    }

    fn read_addrs(
        &mut self,
        start_addr: <Self::Arch as gdbstub::arch::Arch>::Usize,
        data: &mut [u8],
    ) -> gdbstub::target::TargetResult<usize, Self> {
        self.tx
            .send(DebuggerToCpuMessage::ReadMemory {
                start_address: start_addr,
                amount: data.len(),
            })
            .map_err(|_| gdbstub::target::TargetError::Fatal(FatalError::ConnectionLost))?;
        let CpuToDebuggerMessage::Memory(cpu_data) = self
            .rx
            .recv()
            .map_err(|_| gdbstub::target::TargetError::Fatal(FatalError::ConnectionLost))?
        else {
            return Err(gdbstub::target::TargetError::Fatal(
                FatalError::UnexpectedMessage,
            ));
        };
        data[..cpu_data.len()].copy_from_slice(&cpu_data);
        Ok(cpu_data.len())
    }

    fn write_addrs(
        &mut self,
        start_addr: <Self::Arch as gdbstub::arch::Arch>::Usize,
        data: &[u8],
    ) -> gdbstub::target::TargetResult<(), Self> {
        self.tx
            .send(DebuggerToCpuMessage::WriteMemory {
                start_address: start_addr,
                data: data.into(),
            })
            .map_err(|_| gdbstub::target::TargetError::Fatal(FatalError::ConnectionLost))?;
        Ok(())
    }

    #[inline(always)]
    fn support_resume(
        &mut self,
    ) -> Option<gdbstub::target::ext::base::singlethread::SingleThreadResumeOps<'_, Self>> {
        Some(self)
    }
}

impl gdbstub::target::ext::base::singlethread::SingleThreadResume for Target {
    fn resume(&mut self, signal: Option<gdbstub::common::Signal>) -> Result<(), Self::Error> {
        if signal.is_some() {
            return Err(FatalError::UnsupportedOperation);
        }
        self.tx
            .send(DebuggerToCpuMessage::SetNextAction(NextCpuAction::Resume))
            .map_err(|_| FatalError::ConnectionLost)?;
        Ok(())
    }

    #[inline(always)]
    fn support_single_step(
        &mut self,
    ) -> Option<gdbstub::target::ext::base::singlethread::SingleThreadSingleStepOps<'_, Self>> {
        Some(self)
    }
}

impl gdbstub::target::ext::base::singlethread::SingleThreadSingleStep for Target {
    fn step(&mut self, signal: Option<gdbstub::common::Signal>) -> Result<(), Self::Error> {
        if signal.is_some() {
            return Err(FatalError::UnsupportedOperation);
        }
        self.tx
            .send(DebuggerToCpuMessage::SetNextAction(NextCpuAction::Step))
            .map_err(|_| FatalError::ConnectionLost)?;
        Ok(())
    }
}

impl gdbstub::target::ext::breakpoints::Breakpoints for Target {
    #[inline(always)]
    fn support_sw_breakpoint(
        &mut self,
    ) -> Option<gdbstub::target::ext::breakpoints::SwBreakpointOps<'_, Self>> {
        Some(self)
    }
}

impl gdbstub::target::ext::breakpoints::SwBreakpoint for Target {
    fn add_sw_breakpoint(
        &mut self,
        addr: <Self::Arch as gdbstub::arch::Arch>::Usize,
        _kind: <Self::Arch as gdbstub::arch::Arch>::BreakpointKind,
    ) -> gdbstub::target::TargetResult<bool, Self> {
        self.tx
            .send(DebuggerToCpuMessage::AddBreakpoint(addr))
            .map_err(|_| gdbstub::target::TargetError::Fatal(FatalError::ConnectionLost))?;
        Ok(true)
    }

    fn remove_sw_breakpoint(
        &mut self,
        addr: <Self::Arch as gdbstub::arch::Arch>::Usize,
        _kind: <Self::Arch as gdbstub::arch::Arch>::BreakpointKind,
    ) -> gdbstub::target::TargetResult<bool, Self> {
        self.tx
            .send(DebuggerToCpuMessage::RemoveBreakpoint(addr))
            .map_err(|_| gdbstub::target::TargetError::Fatal(FatalError::ConnectionLost))?;
        Ok(true)
    }
}

pub enum Arch65C02 {}

impl gdbstub::arch::Arch for Arch65C02 {
    type Usize = u16;
    type Registers = Registers;
    type BreakpointKind = ();
    type RegId = RegId;

    fn target_description_xml() -> Option<&'static str> {
        Some(
            r#"<?xml version="1.0"?>
<!DOCTYPE target SYSTEM "gdb-target.dtd">
<target version="1.0">
    <architecture>65c02</architecture>
    <feature name="org.gnu.gdb.65c02.cpu">
        <flags id="status_type" size="1">
            <field name="C" start="0" end="0" />
            <field name="Z" start="1" end="1" />
            <field name="I" start="2" end="2" />
            <field name="D" start="3" end="3" />
            <field name="B" start="4" end="4" />
            <field name="V" start="6" end="6" />
            <field name="N" start="7" end="7" />
        </flags>
        <reg name="A" bitsize="8" group="general" />
        <reg name="X" bitsize="8" group="index" />
        <reg name="Y" bitsize="8" group="index" />
        <reg name="S" bitsize="8" group="control" type="data_ptr" />
        <reg name="P" bitsize="8" group="control" type="status_type" />
        <reg name="PC" bitsize="16" group="control" type="code_ptr" />
    </feature>
</target>"#,
        )
    }

    fn lldb_register_info(reg_id: usize) -> Option<gdbstub::arch::lldb::RegisterInfo<'static>> {
        match reg_id {
            0 => Some(gdbstub::arch::lldb::RegisterInfo::Register(
                gdbstub::arch::lldb::Register {
                    name: "A",
                    alt_name: None,
                    bitsize: 8,
                    offset: 0,
                    encoding: gdbstub::arch::lldb::Encoding::Uint,
                    format: gdbstub::arch::lldb::Format::Hex,
                    set: "general",
                    gcc: None,
                    dwarf: None,
                    generic: Some(gdbstub::arch::lldb::Generic::Arg1),
                    container_regs: None,
                    invalidate_regs: None,
                },
            )),
            1 => Some(gdbstub::arch::lldb::RegisterInfo::Register(
                gdbstub::arch::lldb::Register {
                    name: "X",
                    alt_name: None,
                    bitsize: 8,
                    offset: 1,
                    encoding: gdbstub::arch::lldb::Encoding::Uint,
                    format: gdbstub::arch::lldb::Format::Hex,
                    set: "general",
                    gcc: None,
                    dwarf: None,
                    generic: Some(gdbstub::arch::lldb::Generic::Arg2),
                    container_regs: None,
                    invalidate_regs: None,
                },
            )),
            2 => Some(gdbstub::arch::lldb::RegisterInfo::Register(
                gdbstub::arch::lldb::Register {
                    name: "Y",
                    alt_name: None,
                    bitsize: 8,
                    offset: 2,
                    encoding: gdbstub::arch::lldb::Encoding::Uint,
                    format: gdbstub::arch::lldb::Format::Hex,
                    set: "general",
                    gcc: None,
                    dwarf: None,
                    generic: Some(gdbstub::arch::lldb::Generic::Arg3),
                    container_regs: None,
                    invalidate_regs: None,
                },
            )),
            3 => Some(gdbstub::arch::lldb::RegisterInfo::Register(
                gdbstub::arch::lldb::Register {
                    name: "S",
                    alt_name: None,
                    bitsize: 8,
                    offset: 3,
                    encoding: gdbstub::arch::lldb::Encoding::Uint,
                    format: gdbstub::arch::lldb::Format::Hex,
                    set: "general",
                    gcc: None,
                    dwarf: None,
                    generic: Some(gdbstub::arch::lldb::Generic::Sp),
                    container_regs: None,
                    invalidate_regs: None,
                },
            )),
            4 => Some(gdbstub::arch::lldb::RegisterInfo::Register(
                gdbstub::arch::lldb::Register {
                    name: "P",
                    alt_name: None,
                    bitsize: 8,
                    offset: 4,
                    encoding: gdbstub::arch::lldb::Encoding::Uint,
                    format: gdbstub::arch::lldb::Format::Binary,
                    set: "general",
                    gcc: None,
                    dwarf: None,
                    generic: Some(gdbstub::arch::lldb::Generic::Flags),
                    container_regs: None,
                    invalidate_regs: None,
                },
            )),
            5 => Some(gdbstub::arch::lldb::RegisterInfo::Register(
                gdbstub::arch::lldb::Register {
                    name: "PC",
                    alt_name: None,
                    bitsize: 16,
                    offset: 5,
                    encoding: gdbstub::arch::lldb::Encoding::Uint,
                    format: gdbstub::arch::lldb::Format::Hex,
                    set: "general",
                    gcc: None,
                    dwarf: None,
                    generic: Some(gdbstub::arch::lldb::Generic::Pc),
                    container_regs: None,
                    invalidate_regs: None,
                },
            )),
            _ => Some(gdbstub::arch::lldb::RegisterInfo::Done),
        }
    }
}

#[derive(Debug, Default, Copy, Clone, Eq, PartialEq)]
pub struct Registers {
    a: u8,
    x: u8,
    y: u8,
    s: u8,
    p: u8,
    pc: u16,
}

impl gdbstub::arch::Registers for Registers {
    type ProgramCounter = u16;

    fn pc(&self) -> Self::ProgramCounter {
        self.pc
    }

    fn gdb_serialize(&self, mut write_byte: impl FnMut(Option<u8>)) {
        write_byte(Some(self.a));
        write_byte(Some(self.x));
        write_byte(Some(self.y));
        write_byte(Some(self.s));
        write_byte(Some(self.p));
        let [lo, hi] = self.pc.to_le_bytes();
        write_byte(Some(lo));
        write_byte(Some(hi));
    }

    fn gdb_deserialize(&mut self, bytes: &[u8]) -> Result<(), ()> {
        self.a = bytes[0];
        self.x = bytes[1];
        self.y = bytes[2];
        self.s = bytes[3];
        self.p = bytes[4];
        self.pc = u16::from_le_bytes([bytes[5], bytes[6]]);
        Ok(())
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum RegId {
    A,
    X,
    Y,
    S,
    P,
    Pc,
}

impl gdbstub::arch::RegId for RegId {
    fn from_raw_id(id: usize) -> Option<(Self, Option<std::num::NonZeroUsize>)> {
        match id {
            0 => Some((Self::A, Some(NonZeroUsize::new(1).expect("non-zero")))),
            1 => Some((Self::X, Some(NonZeroUsize::new(1).expect("non-zero")))),
            2 => Some((Self::Y, Some(NonZeroUsize::new(1).expect("non-zero")))),
            3 => Some((Self::S, Some(NonZeroUsize::new(1).expect("non-zero")))),
            4 => Some((Self::P, Some(NonZeroUsize::new(1).expect("non-zero")))),
            5 => Some((Self::Pc, Some(NonZeroUsize::new(2).expect("non-zero")))),
            _ => None,
        }
    }

    fn to_raw_id(&self) -> Option<usize> {
        Some(match self {
            RegId::A => 0,
            RegId::X => 1,
            RegId::Y => 2,
            RegId::S => 3,
            RegId::P => 4,
            RegId::Pc => 5,
        })
    }
}
