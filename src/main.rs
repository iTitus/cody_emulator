use clap::{Parser, ValueEnum};
use clap_num::maybe_hex;
use cody_emulator::assembler::disassemble;
use cody_emulator::cpu;
use cody_emulator::frontend;
use log::info;
use std::env;
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    /// Load the given binary file into memory (by default at address 0xE000), load address can be changed with the --load-address option
    file: Option<PathBuf>,

    /// DEPRECATED (use --cartridge instead): Load the binary file as a cartridge, expects the file to have a cartridge header
    #[arg(requires = "file", long, default_value_t = false)]
    #[deprecated = "use --cartridge instead"]
    as_cartridge: bool,

    /// Change the load address of the binary file, default is 0xE000
    #[arg(requires = "file", long, value_parser=maybe_hex::<u16>)]
    load_address: Option<u16>,

    /// Load the given binary file into the RAM (address 0x0200)
    #[arg(long)]
    ram: Option<PathBuf>,

    /// Load the given binary file into the shared RAM (address 0xA000)
    #[arg(long)]
    shared_ram: Option<PathBuf>,

    /// Load the given binary file into the ROM (address 0xE000), default is CodyBASIC
    #[arg(long)]
    rom: Option<PathBuf>,

    /// Load the given binary file as a cartridge, expects the file to have a cartridge header, can be used multiple times
    #[arg(long)]
    cartridge: Vec<PathBuf>,

    /// Override Non-Maskable Interrupt Vector (0xFFFA)
    #[arg(long, value_parser=maybe_hex::<u16>)]
    nmi_vector: Option<u16>,

    /// Override Reset Vector (0xFFFC)
    #[arg(long, value_parser=maybe_hex::<u16>)]
    reset_vector: Option<u16>,

    /// Override Interrupt Vector (0xFFFE)
    #[arg(long, value_parser=maybe_hex::<u16>)]
    irq_vector: Option<u16>,

    /// Path of file used to fill the UART1 receive buffer with bytes
    #[arg(group = "uart1-source-group", long)]
    uart1_source: Option<PathBuf>,

    /// This option will normalize newlines when reading text data for the UART.
    /// By default this is automatically detected from the file extension of the UART source path.
    ///
    /// Use this when your input text file might have CRLF-style line endings or is missing the corrent amount of newlines at the end to make sure it works for CodyBASIC's LOAD 1,0 command.
    #[arg(
        requires = "uart1_source",
        conflicts_with = "dont_fix_newlines",
        long,
        default_value_t = false
    )]
    fix_newlines: bool,

    /// This option will pass UART data through as-is.
    #[arg(
        requires = "uart1_source",
        conflicts_with = "fix_newlines",
        long,
        default_value_t = false
    )]
    dont_fix_newlines: bool,

    /// Emulate the keyboard by physically mapping the cody keyboard, without respecting the host's layout.
    /// In physical mode the second joystick is bound to the numpad.
    #[arg(long, default_value_t = false)]
    physical_keyboard: bool,

    /// Run the cpu as fast as possible.
    #[arg(long, default_value_t = false)]
    fast: bool,

    /// Make the NMI/RESET/IRQ vectors writable during runtime.
    #[arg(long, default_value_t = false)]
    writable_vectors: bool,

    /// Zero initialize the RAM instead of using random bytes.
    #[arg(long, default_value_t = false)]
    zero_initialization: bool,

    /// Color palette used for rendering.
    #[arg(long, value_enum, default_value_t)]
    palette: CliPalette,

    /// Disable sound playback.
    #[arg(long, default_value_t = false)]
    no_sound: bool,

    /// DC Blocker (Audio Filter) P parameter.
    #[arg(conflicts_with = "no_sound", long, default_value_t = 0.995)]
    dc_blocker_parameter: f64,

    /// Start the given debugger and pause the cpu.
    #[arg(long, value_enum, default_value_t)]
    debugger: CliDebuggerType,

    /// Set the TCP port for the gdbstub.
    #[arg(requires = "debugger", long, default_value_t = 9001)]
    gdb_port: u16,

    /// Each time this option is added increases the default logging level
    #[arg(short, long, action = clap::ArgAction::Count)]
    verbose: u8,
}

#[derive(Debug, Default, Copy, Clone, ValueEnum)]
enum CliPalette {
    #[default]
    Standard,
    Alternative,
}

impl CliPalette {
    fn as_color_array(self) -> [cody_emulator::device::vid::Color; 16] {
        match self {
            Self::Standard => cody_emulator::device::vid::Color::DEFAULT_PALETTE,
            Self::Alternative => cody_emulator::device::vid::Color::ALTERNATIVE_PALETTE,
        }
    }
}

#[derive(Debug, Default, Copy, Clone, ValueEnum)]
enum CliDebuggerType {
    #[default]
    None,
    Builtin,
    Gdbstub,
}

pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    // To change the log level, set the `RUST_LOG` environment variable. See the `env_logger`
    // documentation for more information.
    unsafe {
        if env::var(env_logger::DEFAULT_FILTER_ENV).is_err() {
            match cli.verbose {
                0 => env::set_var(env_logger::DEFAULT_FILTER_ENV, "info"),
                1 => env::set_var(env_logger::DEFAULT_FILTER_ENV, "debug"),
                2.. => env::set_var(env_logger::DEFAULT_FILTER_ENV, "trace"),
            }
        }
    }
    env_logger::init();

    let mut memory_map = vec![];
    let mut rom_written = false;

    #[allow(deprecated)]
    if let Some(rom) = &cli.file {
        memory_map.push(frontend::MemoryMapEntry {
            source: frontend::DataSource::File(rom.clone()),
            target: if cli.as_cartridge {
                frontend::MemoryMapEntryTarget::Cartridge
            } else {
                frontend::MemoryMapEntryTarget::Target {
                    pos: cli.load_address.unwrap_or(frontend::ROM_START),
                    end: None,
                }
            },
        });
        rom_written = true;
    }
    if let Some(ram) = &cli.ram {
        memory_map.push(frontend::MemoryMapEntry {
            source: frontend::DataSource::File(ram.clone()),
            target: frontend::MemoryMapEntryTarget::Target {
                pos: frontend::FREE_RAM_START,
                end: None,
            },
        });
    }
    if let Some(shared_ram) = &cli.shared_ram {
        memory_map.push(frontend::MemoryMapEntry {
            source: frontend::DataSource::File(shared_ram.clone()),
            target: frontend::MemoryMapEntryTarget::Target {
                pos: frontend::PROPELLER_RAM_SIZE,
                end: None,
            },
        });
    }
    if let Some(rom) = &cli.rom {
        memory_map.push(frontend::MemoryMapEntry {
            source: frontend::DataSource::File(rom.clone()),
            target: frontend::MemoryMapEntryTarget::Target {
                pos: frontend::ROM_START,
                end: None,
            },
        });
        rom_written = true;
    }
    if !rom_written {
        info!("Using codybasic.bin as ROM");
        memory_map.push(frontend::MemoryMapEntry {
            source: frontend::DataSource::Bytes(frontend::CODYBASIC.to_vec()),
            target: frontend::MemoryMapEntryTarget::Target {
                pos: frontend::ROM_START,
                end: None,
            },
        });
    }

    for cartridge in &cli.cartridge {
        memory_map.push(frontend::MemoryMapEntry {
            source: frontend::DataSource::File(cartridge.clone()),
            target: frontend::MemoryMapEntryTarget::Cartridge,
        });
    }

    if let Some(nmi_vector) = cli.nmi_vector {
        info!("Setting nmi vector to 0x{nmi_vector:04X}");
        memory_map.push(frontend::MemoryMapEntry {
            source: frontend::DataSource::Bytes(nmi_vector.to_le_bytes().into()),
            target: frontend::MemoryMapEntryTarget::Target {
                pos: cpu::NMI_VECTOR,
                end: None,
            },
        });
    }
    if let Some(reset_vector) = cli.reset_vector {
        info!("Setting reset vector to 0x{reset_vector:04X}");
        memory_map.push(frontend::MemoryMapEntry {
            source: frontend::DataSource::Bytes(reset_vector.to_le_bytes().into()),
            target: frontend::MemoryMapEntryTarget::Target {
                pos: cpu::RESET_VECTOR,
                end: None,
            },
        });
    }
    if let Some(irq_vector) = cli.irq_vector {
        info!("Setting irq vector to 0x{irq_vector:04X}");
        memory_map.push(frontend::MemoryMapEntry {
            source: frontend::DataSource::Bytes(irq_vector.to_le_bytes().into()),
            target: frontend::MemoryMapEntryTarget::Target {
                pos: cpu::IRQ_VECTOR,
                end: None,
            },
        });
    }

    frontend::start(frontend::FrontendOptions {
        memory_map,
        uart1: if let Some(uart1_source) = cli.uart1_source {
            let fix_newlines = match (cli.fix_newlines, cli.dont_fix_newlines) {
                (true, true) => unreachable!(),
                (false, false) => {
                    if let Some(ext) = uart1_source.extension()
                        && (ext.eq_ignore_ascii_case("bas") || ext.eq_ignore_ascii_case("txt"))
                    {
                        true
                    } else {
                        false
                    }
                }
                (true, _) => true,
                (_, true) => false,
            };
            let data = frontend::DataSource::File(uart1_source);
            Some(if fix_newlines {
                frontend::DataSource::NormalizedLineEndings(data.into())
            } else {
                data
            })
        } else {
            None
        },
        physical_keyboard: cli.physical_keyboard,
        fast: cli.fast,
        writable_vectors: cli.writable_vectors,
        palette: cli.palette.as_color_array(),
        no_sound: cli.no_sound,
        dc_blocker_parameter: if cli.dc_blocker_parameter > 0.0 {
            Some(cli.dc_blocker_parameter)
        } else {
            None
        },
        debugger: match cli.debugger {
            CliDebuggerType::None => None,
            CliDebuggerType::Builtin => Some(crate::frontend::DebuggerType::Builtin),
            CliDebuggerType::Gdbstub => {
                Some(crate::frontend::DebuggerType::Gdbstub { port: cli.gdb_port })
            }
        },
        guess_reset_vector: true,
        random_ram: !cli.zero_initialization,
    })?;
    Ok(())
}

#[allow(dead_code)]
fn dis(data: &[u8]) {
    let instructions = disassemble(data);
    for insn in instructions {
        println!("{insn}");
    }
}
