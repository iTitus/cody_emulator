# cody_emulator

Emulate the [Cody Computer](https://www.codycomputer.org/).

Contains a 65C02 emulator, debugger and a re-implementation of the Cody firmware.

This emulator ships with a copy of CodyBASIC courtesy of fjmilens3 licensed under GPLv3. Source code and binaries can be found at https://github.com/fjmilens3/cody-computer/.

## Running from source
```
> cargo run --release -- --help
Usage: cody_emulator [OPTIONS] [FILE]

Arguments:
  [FILE]  Load the given binary file into memory (by default at address 0xE000), load address can be changed with the --load-address option

Options:
      --as-cartridge
          DEPRECATED (use --cartridge instead): Load the binary file as a cartridge, expects the file to have a cartridge header
      --load-address <LOAD_ADDRESS>
          Change the load address of the binary file, default is 0xE000
      --ram <RAM>
          Load the given binary file into the RAM (address 0x0200)
      --shared-ram <SHARED_RAM>
          Load the given binary file into the shared RAM (address 0xA000)
      --rom <ROM>
          Load the given binary file into the ROM (address 0xE000), default is CodyBASIC
      --cartridge <CARTRIDGE>
          Load the given binary file as a cartridge, expects the file to have a cartridge header, can be used multiple times
      --nmi-vector <NMI_VECTOR>
          Override Non-Maskable Interrupt Vector (0xFFFA)
      --reset-vector <RESET_VECTOR>
          Override Reset Vector (0xFFFC)
      --irq-vector <IRQ_VECTOR>
          Override Interrupt Vector (0xFFFE)
      --uart1-source <UART1_SOURCE>
          Path of file used to fill the UART1 receive buffer with bytes
      --fix-newlines
          This option will normalize newlines when reading text data for the UART. By default this is automatically detected from the file extension of the UART source path
      --dont-fix-newlines
          This option will pass UART data through as-is
      --physical-keyboard
          Emulate the keyboard by physically mapping the cody keyboard, without respecting the host's layout. In physical mode the second joystick is bound to the numpad
      --fast
          Run the cpu as fast as possible
      --writable-vectors
          Make the NMI/RESET/IRQ vectors writable during runtime
      --zero-initialization
          Zero initialize the RAM instead of using random bytes
      --palette <PALETTE>
          Color palette used for rendering [default: standard] [possible values: standard, alternative]
      --no-sound
          Disable sound playback
      --dc-blocker-parameter <DC_BLOCKER_PARAMETER>
          DC Blocker (Audio Filter) P parameter [default: 0.995]
      --debugger <DEBUGGER>
          Start the given debugger and pause the cpu [default: none] [possible values: none, builtin, gdbstub]
      --gdb-port <GDB_PORT>
          Set the TCP port for the gdbstub [default: 9001]
  -v, --verbose...
          Each time this option is added increases the default logging level
  -h, --help
          Print help (see more with '--help')
  -V, --version
          Print version
```

### Examples
Run Cody BASIC: `cargo run --release`
![example_basic.png](docs/example_basic.png)

Run Bitmap example: `cargo run --release -- --cartridge codybitmap.bin`
![example_bitmap.png](docs/example_bitmap.png)

Run Codybros example: `cargo run --release -- --cartridge codybros.bin`
![example_codybros.png](docs/example_codybros.png)

Run Codylander example from UART: `cargo run --release -- --uart1-source codylander.bas`
![example_load_basic.png](docs/example_load_basic.png)
![example_codylander.png](docs/example_codylander.png)

Run Codycart example from UART: `cargo run --release -- --uart1-source codycart.bin`
![example_load_binary.png](docs/example_load_binary.png)
![example_codycart.png](docs/example_codycart.png)
