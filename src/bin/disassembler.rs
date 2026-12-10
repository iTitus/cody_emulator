use cody_emulator::assembler::disassemble;

fn main() {
    let data = include_bytes!("../codybasic.bin");
    let instructions = disassemble(0xE000, data);
    for insn in instructions {
        println!("{insn}");
    }
}
