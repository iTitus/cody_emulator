use crate::opcode::{AddressingMode, InstructionMeta, Opcode, get_instruction, get_instructions};
use itertools::Itertools;
use std::collections::{HashMap, HashSet};
use std::fmt::{Display, Formatter};
use std::io::Write;
use strum::Display;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AssemblerError {
    #[error("generic error: {0}")]
    Generic(String),
    #[error("double label: {0}")]
    DoubleLabel(String),
    #[error("unknown label: {0}")]
    UnknownLabel(String),
    #[error("address overflow")]
    AddressOverflow,
    #[error("invalid opcode")]
    InvalidOpcode,
    #[error("parameter mismatch: {0}")]
    ParameterMismatch(String),
    #[error("jump too far")]
    JumpTooFar,
    #[error("io error: {0}")]
    IO(#[from] std::io::Error),
}

pub trait MnemonicDSL: Sized {
    fn labelled(self, label: impl Into<String>) -> Instruction {
        self.labelled_with(label, Parameter::None)
    }

    fn labelled_with(self, label: impl Into<String>, parameter: Parameter) -> Instruction;

    fn with(self, parameter: Parameter) -> Instruction;

    fn instruction(self) -> Instruction {
        self.with(Parameter::None)
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash, Display)]
pub enum Mnemonic {
    #[strum(to_string = "{0}")]
    Opcode(Opcode),
    #[strum(to_string = "{0}")]
    PseudoOp(PseudoInstruction),
}

impl<T: Into<Mnemonic>> MnemonicDSL for T {
    fn labelled_with(self, label: impl Into<String>, parameter: Parameter) -> Instruction {
        Instruction {
            label: Some(label.into()),
            mnemonic: self.into(),
            parameter,
        }
    }

    fn with(self, parameter: Parameter) -> Instruction {
        Instruction {
            label: None,
            mnemonic: self.into(),
            parameter,
        }
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash, Display)]
pub enum PseudoInstruction {
    BBR,
    BBS,
    RMB,
    SMB,
}

impl From<PseudoInstruction> for Mnemonic {
    fn from(value: PseudoInstruction) -> Self {
        Self::PseudoOp(value)
    }
}

impl From<Opcode> for Mnemonic {
    fn from(value: Opcode) -> Self {
        Self::Opcode(value)
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Parameter {
    None,
    A,
    X,
    Y,
    Immediate(u8),
    Absolute(u16),
    Label(String),
    Indirect(Box<Parameter>),
    List(Vec<Parameter>),
}

impl Display for Parameter {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Parameter::None => write!(f, "None")?,
            Parameter::A => write!(f, "A")?,
            Parameter::X => write!(f, "X")?,
            Parameter::Y => write!(f, "Y")?,
            Parameter::Immediate(value) => write!(f, "#${value:02X}")?,
            Parameter::Absolute(value) => {
                if *value <= 255 {
                    write!(f, "${value:02X}")?
                } else {
                    write!(f, "${value:04X}")?
                }
            }
            Parameter::Label(label) => write!(f, "{label}")?,
            Parameter::Indirect(parameter) => write!(f, "({parameter})")?,
            Parameter::List(parameters) => {
                if parameters.is_empty() {
                    write!(f, "None")?;
                } else {
                    let mut first = true;
                    for p in parameters {
                        if !first {
                            write!(f, ",")?;
                        }
                        write!(f, "{p}")?;
                        first = false;
                    }
                }
            }
        }
        Ok(())
    }
}

impl Parameter {
    pub fn label(label: impl Into<String>) -> Self {
        Self::Label(label.into())
    }

    pub fn indirect(parameter: Parameter) -> Self {
        Self::Indirect(Box::new(parameter))
    }

    pub fn list(parameters: impl Into<Vec<Parameter>>) -> Self {
        Self::List(parameters.into())
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Instruction {
    label: Option<String>,
    mnemonic: Mnemonic,
    parameter: Parameter,
}

impl Display for Instruction {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        if let Some(label) = &self.label {
            write!(f, "{label}: ")?;
        }
        write!(f, "{}", self.mnemonic)?;
        if self.parameter != Parameter::None {
            write!(f, " {}", self.parameter)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub enum AssembledParameter {
    Label(String),
    U8(u8),
    U16(u16),
}

#[derive(Debug, Clone)]
pub struct AssembledInstruction {
    instruction: &'static InstructionMeta,
    parameter_1: Option<AssembledParameter>,
    parameter_2: Option<AssembledParameter>,
}

impl AssembledInstruction {
    fn assemble(instruction: &Instruction) -> Result<Self, AssemblerError> {
        match instruction.mnemonic {
            Mnemonic::Opcode(opcode) => {
                let candidates = get_instructions(opcode);
                let ((mut mode_1, mut parameter_1), mode_param_2) =
                    Self::parse_parameters(instruction)?;
                let (mode_2, parameter_2) = if let Some((x, y)) = mode_param_2 {
                    (x, y)
                } else {
                    (AddressingMode::None, None)
                };

                // zeropage optimizations (only for parameter_1)
                if let Some(AssembledParameter::U16(number)) = parameter_1
                    && (0..=u8::MAX as u16).contains(&number)
                {
                    let mut zp_optimize = |abs_mode: AddressingMode, zp_mode: AddressingMode| {
                        if mode_1 == abs_mode && candidates.iter().any(|c| c.parameter_1 == zp_mode)
                        {
                            mode_1 = zp_mode;
                            parameter_1 = Some(AssembledParameter::U8(number as u8));
                        }
                    };

                    zp_optimize(AddressingMode::Absolute, AddressingMode::ZeroPage);
                    zp_optimize(
                        AddressingMode::AbsoluteIndexedX,
                        AddressingMode::ZeroPageIndexedX,
                    );
                    zp_optimize(
                        AddressingMode::AbsoluteIndexedY,
                        AddressingMode::ZeroPageIndexedY,
                    );
                    zp_optimize(
                        AddressingMode::AbsoluteIndirect,
                        AddressingMode::ZeroPageIndirect,
                    );
                    zp_optimize(
                        AddressingMode::AbsoluteIndexedIndirectX,
                        AddressingMode::ZeroPageIndexedIndirectX,
                    );
                }

                // special handling for labels
                if matches!(parameter_1, Some(AssembledParameter::Label(_)))
                    || matches!(parameter_2, Some(AssembledParameter::Label(_)))
                {
                    // only works when there is one possible opcode
                    // TODO: implement selection between relative and absolute
                    let candidate = candidates.iter().exactly_one().map_err(|_| {
                        AssemblerError::ParameterMismatch(format!(
                            "multiple candidates for labelled instruction {:?}",
                            instruction.mnemonic
                        ))
                    })?;
                    return Ok(AssembledInstruction {
                        instruction: candidate,
                        parameter_1,
                        parameter_2,
                    });
                }

                for candidate in candidates {
                    // special handling for BRK with no argument
                    if candidate.opcode == Opcode::BRK
                        && matches!(mode_1, AddressingMode::None)
                        && mode_2 == AddressingMode::None
                        && parameter_2.is_none()
                        && let Some(AssembledParameter::U8(_)) = parameter_1
                    {
                        return Ok(AssembledInstruction {
                            instruction: candidate,
                            parameter_1,
                            parameter_2,
                        });
                    }

                    // TODO: better matching for not exactly fitting addressing modes
                    match (candidate.parameter_1, mode_1, candidate.parameter_2, mode_2) {
                        (p1, m1, p2, m2) if p1 == m1 && p2 == m2 => {
                            return Ok(AssembledInstruction {
                                instruction: candidate,
                                parameter_1,
                                parameter_2,
                            });
                        }
                        _ => {}
                    }
                }

                Err(AssemblerError::ParameterMismatch(format!(
                    "could not find matching instruction for {:?}",
                    instruction.mnemonic
                )))
            }
            Mnemonic::PseudoOp(pseudo) => match pseudo {
                PseudoInstruction::BBR => todo!(),
                PseudoInstruction::BBS => todo!(),
                PseudoInstruction::RMB => todo!(),
                PseudoInstruction::SMB => todo!(),
            },
        }
    }

    #[allow(clippy::type_complexity)]
    fn parse_parameters(
        instruction: &Instruction,
    ) -> Result<
        (
            (AddressingMode, Option<AssembledParameter>),
            Option<(AddressingMode, Option<AssembledParameter>)>,
        ),
        AssemblerError,
    > {
        Ok(match &instruction.parameter {
            Parameter::None => ((AddressingMode::None, None), None),
            Parameter::A => ((AddressingMode::Accumulator, None), None),
            Parameter::Immediate(number) => (
                (
                    AddressingMode::Immediate,
                    Some(AssembledParameter::U8(*number)),
                ),
                None,
            ),
            Parameter::Absolute(number) => (
                (
                    AddressingMode::Absolute,
                    Some(AssembledParameter::U16(*number)),
                ),
                None,
            ),
            Parameter::Label(label) => (
                (
                    AddressingMode::None, // placeholder
                    Some(AssembledParameter::Label(label.to_string())),
                ),
                None,
            ),
            Parameter::Indirect(inner) => match inner.as_ref() {
                Parameter::Absolute(number) => (
                    (
                        AddressingMode::AbsoluteIndirect,
                        Some(AssembledParameter::U16(*number)),
                    ),
                    None,
                ),
                Parameter::List(inner) => match inner.as_slice() {
                    [Parameter::Absolute(number), Parameter::X] => (
                        (
                            AddressingMode::AbsoluteIndexedIndirectX,
                            Some(AssembledParameter::U16(*number)),
                        ),
                        None,
                    ),
                    [Parameter::Label(label), Parameter::X] => (
                        (
                            AddressingMode::AbsoluteIndexedIndirectX,
                            Some(AssembledParameter::Label(label.to_string())),
                        ),
                        None,
                    ),
                    _ => {
                        return Err(AssemblerError::ParameterMismatch(format!(
                            "could not match parameters with addressing mode: {:?}",
                            instruction.mnemonic
                        )));
                    }
                },
                _ => {
                    return Err(AssemblerError::ParameterMismatch(format!(
                        "could not match parameters with addressing mode: {:?}",
                        instruction.mnemonic
                    )));
                }
            },
            Parameter::List(inner) => match inner.as_slice() {
                [Parameter::Absolute(number), Parameter::X] => (
                    (
                        AddressingMode::AbsoluteIndexedX,
                        Some(AssembledParameter::U16(*number)),
                    ),
                    None,
                ),
                [Parameter::Label(label), Parameter::X] => (
                    (
                        AddressingMode::AbsoluteIndexedX,
                        Some(AssembledParameter::Label(label.to_string())),
                    ),
                    None,
                ),
                [Parameter::Absolute(number), Parameter::Y] => (
                    (
                        AddressingMode::AbsoluteIndexedY,
                        Some(AssembledParameter::U16(*number)),
                    ),
                    None,
                ),
                [Parameter::Label(label), Parameter::Y] => (
                    (
                        AddressingMode::AbsoluteIndexedY,
                        Some(AssembledParameter::Label(label.to_string())),
                    ),
                    None,
                ),
                [Parameter::Indirect(inner), Parameter::Y] => match inner.as_ref() {
                    Parameter::Absolute(number) if (0..=u8::MAX as u16).contains(number) => (
                        (
                            AddressingMode::ZeroPageIndirectIndexedY,
                            Some(AssembledParameter::U16(*number)),
                        ),
                        None,
                    ),
                    _ => {
                        return Err(AssemblerError::ParameterMismatch(format!(
                            "could not match parameters with addressing mode: {:?}",
                            instruction.mnemonic
                        )));
                    }
                },
                [Parameter::Absolute(number), Parameter::Label(label)] => (
                    (
                        AddressingMode::Absolute,
                        Some(AssembledParameter::U16(*number)),
                    ),
                    Some((
                        AddressingMode::ProgramCounterRelative,
                        Some(AssembledParameter::Label(label.to_string())),
                    )),
                ),
                _ => {
                    return Err(AssemblerError::ParameterMismatch(format!(
                        "could not match parameters with addressing mode: {:?}",
                        instruction.mnemonic
                    )));
                }
            },
            _ => {
                return Err(AssemblerError::ParameterMismatch(format!(
                    "could not match parameters with addressing mode: {:?}",
                    instruction.mnemonic
                )));
            }
        })
    }

    fn fill_label(
        parameter: &mut AssembledParameter,
        addressing_mode: AddressingMode,
        address: u16,
        labels: &HashMap<String, u16>,
    ) -> Result<(), AssemblerError> {
        if let AssembledParameter::Label(label) = parameter {
            let resolved = labels
                .get(label)
                .copied()
                .ok_or_else(|| AssemblerError::UnknownLabel((*label).to_string()))?;
            match addressing_mode {
                AddressingMode::ProgramCounterRelative => {
                    // pc + n = resolved <=> n = resolved - pc
                    let diff = if resolved < address {
                        let d = address - resolved;
                        if (0..=128).contains(&d) {
                            // 128u16 as i8 is -128
                            // (-128i8).wrapping_neg() is -128
                            Ok((d as i8).wrapping_neg())
                        } else {
                            Err(AssemblerError::JumpTooFar)
                        }
                    } else {
                        let d = resolved - address;
                        if (0..=127).contains(&d) {
                            Ok(d as i8)
                        } else {
                            Err(AssemblerError::JumpTooFar)
                        }
                    }?;
                    *parameter = AssembledParameter::U8(diff as u8);
                }
                AddressingMode::Absolute
                | AddressingMode::AbsoluteIndexedX
                | AddressingMode::AbsoluteIndexedY
                | AddressingMode::AbsoluteIndirect
                | AddressingMode::AbsoluteIndexedIndirectX => {
                    *parameter = AssembledParameter::U16(resolved);
                }
                _ => {
                    return Err(AssemblerError::ParameterMismatch(format!(
                        "could not replace label with actual address: {addressing_mode:?}"
                    )));
                }
            }
        }
        Ok(())
    }

    fn fill_labels(
        &mut self,
        address: u16,
        labels: &HashMap<String, u16>,
    ) -> Result<(), AssemblerError> {
        if let Some(parameter_1) = &mut self.parameter_1 {
            Self::fill_label(parameter_1, self.instruction.parameter_1, address, labels)?;
        }
        if let Some(parameter_2) = &mut self.parameter_2 {
            Self::fill_label(parameter_2, self.instruction.parameter_2, address, labels)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct Assembly {
    instructions: Vec<Instruction>,
    labels: HashMap<String, u16>,
    assembled_instructions: Vec<AssembledInstruction>,
}

impl Assembly {
    fn from_instructions(instructions: impl Into<Vec<Instruction>>) -> Self {
        Self {
            instructions: instructions.into(),
            labels: HashMap::new(),
            assembled_instructions: vec![],
        }
    }

    fn assemble(&mut self) -> Result<(), AssemblerError> {
        // pass 1: find opcodes and offsets, collect params
        let mut address = 0u16;
        for instruction in &self.instructions {
            if let Some(label) = &instruction.label
                && self.labels.insert(label.to_string(), address).is_some()
            {
                return Err(AssemblerError::DoubleLabel(label.to_string()));
            }

            let assembled = AssembledInstruction::assemble(instruction)?;
            address = address
                .checked_add(assembled.instruction.width())
                .ok_or(AssemblerError::AddressOverflow)?;
            self.assembled_instructions.push(assembled);
        }

        // pass 2: labels
        let mut address = 0u16;
        for (_instruction, assembled) in
            std::iter::zip(&self.instructions, &mut self.assembled_instructions)
        {
            address += assembled.instruction.width();
            assembled.fill_labels(address, &self.labels)?;
        }

        Ok(())
    }

    fn write(&self, mut w: impl Write) -> std::io::Result<()> {
        for assembled in &self.assembled_instructions {
            w.write_all(&[assembled.instruction.byte])?;
            for p in [
                assembled.parameter_1.as_ref(),
                assembled.parameter_2.as_ref(),
            ]
            .iter()
            .flatten()
            {
                match p {
                    AssembledParameter::U8(number) => w.write_all(&[*number])?,
                    AssembledParameter::U16(number) => w.write_all(&number.to_le_bytes())?,
                    AssembledParameter::Label(_) => unreachable!(),
                }
            }
        }
        Ok(())
    }
}

pub fn assemble(instructions: &[Instruction], w: impl Write) -> Result<(), AssemblerError> {
    let mut assembly = Assembly::from_instructions(instructions);
    assembly.assemble()?;
    assembly.write(w)?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct DisassembledInstruction {
    pub instruction: Option<Instruction>,
    pub offset: u16,
    pub bytes: Vec<u8>,
}

impl Display for DisassembledInstruction {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04X}: ", self.offset)?;
        if let Some(instruction) = &self.instruction {
            write!(f, "{instruction}")?;
        } else {
            write!(
                f,
                ".byte {}",
                self.bytes.iter().map(|b| format!("${b:02X}")).join(", ")
            )?;
        }
        Ok(())
    }
}

pub fn disassemble(pc: u16, bytes: &[u8]) -> Vec<DisassembledInstruction> {
    let mut instructions = vec![];
    let mut jump_targets: HashSet<u16> = HashSet::default();

    let mut offset: u16 = 0;
    while (offset as usize) < bytes.len()
        && let Some(current_pc) = pc.checked_add(offset)
    {
        let opcode_index = bytes[offset as usize];

        if let Some(opcode) = get_instruction(opcode_index) {
            let p_width = opcode.parameter_width();
            if let Some(last_index) = offset.checked_add(p_width)
                && (last_index as usize) < bytes.len()
            {
                let param_1 = match opcode.parameter_1 {
                    AddressingMode::None => Parameter::None,
                    AddressingMode::Accumulator => Parameter::A,
                    AddressingMode::Immediate => Parameter::Immediate(bytes[(offset + 1) as usize]),
                    AddressingMode::Absolute => {
                        let target = u16::from_le_bytes([
                            bytes[(offset + 1) as usize],
                            bytes[(offset + 2) as usize],
                        ]);
                        if opcode.opcode.is_jump() {
                            jump_targets.insert(target);
                            Parameter::Label(format!("L_{target:04X}"))
                        } else {
                            Parameter::Absolute(target)
                        }
                    }
                    AddressingMode::AbsoluteIndexedX => Parameter::list([
                        Parameter::Absolute(u16::from_le_bytes([
                            bytes[(offset + 1) as usize],
                            bytes[(offset + 2) as usize],
                        ])),
                        Parameter::X,
                    ]),
                    AddressingMode::AbsoluteIndexedY => Parameter::list([
                        Parameter::Absolute(u16::from_le_bytes([
                            bytes[(offset + 1) as usize],
                            bytes[(offset + 2) as usize],
                        ])),
                        Parameter::Y,
                    ]),
                    AddressingMode::AbsoluteIndirect => {
                        Parameter::indirect(Parameter::Absolute(u16::from_le_bytes([
                            bytes[(offset + 1) as usize],
                            bytes[(offset + 2) as usize],
                        ])))
                    }
                    AddressingMode::AbsoluteIndexedIndirectX => {
                        Parameter::indirect(Parameter::list([
                            Parameter::Absolute(u16::from_le_bytes([
                                bytes[(offset + 1) as usize],
                                bytes[(offset + 2) as usize],
                            ])),
                            Parameter::X,
                        ]))
                    }
                    AddressingMode::ProgramCounterRelative => {
                        let pc_after = current_pc.wrapping_add(opcode.width());
                        let offset = bytes[(offset + 1) as usize] as i8;
                        let target = pc_after.wrapping_add_signed(offset as i16);
                        jump_targets.insert(target);
                        Parameter::Label(format!("L_{target:04X}"))
                    }
                    AddressingMode::ZeroPage => {
                        Parameter::Absolute(bytes[(offset + 1) as usize] as u16)
                    }
                    AddressingMode::ZeroPageIndexedX => Parameter::list([
                        Parameter::Absolute(bytes[(offset + 1) as usize] as u16),
                        Parameter::X,
                    ]),
                    AddressingMode::ZeroPageIndexedY => Parameter::list([
                        Parameter::Absolute(bytes[(offset + 1) as usize] as u16),
                        Parameter::Y,
                    ]),
                    AddressingMode::ZeroPageIndirect => Parameter::indirect(Parameter::Absolute(
                        bytes[(offset + 1) as usize] as u16,
                    )),
                    AddressingMode::ZeroPageIndexedIndirectX => {
                        Parameter::indirect(Parameter::list([
                            Parameter::Absolute(bytes[(offset + 1) as usize] as u16),
                            Parameter::X,
                        ]))
                    }
                    AddressingMode::ZeroPageIndirectIndexedY => Parameter::list([
                        Parameter::indirect(Parameter::Absolute(
                            bytes[(offset + 1) as usize] as u16,
                        )),
                        Parameter::Y,
                    ]),
                };
                offset += opcode.parameter_1.width(); // param 1 width

                let param_2 = match opcode.parameter_2 {
                    AddressingMode::None => Parameter::None,
                    AddressingMode::Accumulator => Parameter::A,
                    AddressingMode::Immediate => Parameter::Immediate(bytes[(offset + 1) as usize]),
                    AddressingMode::Absolute => {
                        let target = u16::from_le_bytes([
                            bytes[(offset + 1) as usize],
                            bytes[(offset + 2) as usize],
                        ]);
                        if opcode.opcode.is_jump() {
                            jump_targets.insert(target);
                            Parameter::Label(format!("L_{target:04X}"))
                        } else {
                            Parameter::Absolute(target)
                        }
                    }
                    AddressingMode::AbsoluteIndexedX => Parameter::list([
                        Parameter::Absolute(u16::from_le_bytes([
                            bytes[(offset + 1) as usize],
                            bytes[(offset + 2) as usize],
                        ])),
                        Parameter::X,
                    ]),
                    AddressingMode::AbsoluteIndexedY => Parameter::list([
                        Parameter::Absolute(u16::from_le_bytes([
                            bytes[(offset + 1) as usize],
                            bytes[(offset + 2) as usize],
                        ])),
                        Parameter::Y,
                    ]),
                    AddressingMode::AbsoluteIndirect => {
                        Parameter::indirect(Parameter::Absolute(u16::from_le_bytes([
                            bytes[(offset + 1) as usize],
                            bytes[(offset + 2) as usize],
                        ])))
                    }
                    AddressingMode::AbsoluteIndexedIndirectX => {
                        Parameter::indirect(Parameter::list([
                            Parameter::Absolute(u16::from_le_bytes([
                                bytes[(offset + 1) as usize],
                                bytes[(offset + 2) as usize],
                            ])),
                            Parameter::X,
                        ]))
                    }
                    AddressingMode::ProgramCounterRelative => {
                        let pc_after = current_pc.wrapping_add(opcode.width());
                        let offset = bytes[(offset + 1) as usize] as i8;
                        let target = pc_after.wrapping_add_signed(offset as i16);
                        jump_targets.insert(target);
                        Parameter::Label(format!("L_{target:04X}"))
                    }
                    AddressingMode::ZeroPage => {
                        Parameter::Absolute(bytes[(offset + 1) as usize] as u16)
                    }
                    AddressingMode::ZeroPageIndexedX => Parameter::list([
                        Parameter::Absolute(bytes[(offset + 1) as usize] as u16),
                        Parameter::X,
                    ]),
                    AddressingMode::ZeroPageIndexedY => Parameter::list([
                        Parameter::Absolute(bytes[(offset + 1) as usize] as u16),
                        Parameter::Y,
                    ]),
                    AddressingMode::ZeroPageIndirect => Parameter::indirect(Parameter::Absolute(
                        bytes[(offset + 1) as usize] as u16,
                    )),
                    AddressingMode::ZeroPageIndexedIndirectX => {
                        Parameter::indirect(Parameter::list([
                            Parameter::Absolute(bytes[(offset + 1) as usize] as u16),
                            Parameter::X,
                        ]))
                    }
                    AddressingMode::ZeroPageIndirectIndexedY => Parameter::list([
                        Parameter::indirect(Parameter::Absolute(
                            bytes[(offset + 1) as usize] as u16,
                        )),
                        Parameter::Y,
                    ]),
                };
                offset += opcode.parameter_2.width(); // param 2 width

                let parameter = match (param_1, param_2) {
                    (p, Parameter::None) | (Parameter::None, p) => p,
                    (p1, p2) => Parameter::list([p1, p2]),
                };

                instructions.push(DisassembledInstruction {
                    instruction: Some(Instruction {
                        label: None,
                        mnemonic: opcode.opcode.into(),
                        parameter,
                    }),
                    offset: current_pc,
                    bytes: bytes[offset as usize..=last_index as usize].to_vec(),
                });

                if last_index == u16::MAX {
                    // special case if the last instruction reaches until 0xFFFF
                    break;
                }
                offset += 1; // opcode width
                continue;
            }
        }

        // fallback due to failure: unknown opcode or missing parameters
        instructions.push(DisassembledInstruction {
            instruction: None,
            offset: current_pc,
            bytes: vec![opcode_index],
        });
        if offset == u16::MAX {
            // special case for the last byte
            break;
        }
        offset += 1; // just the opcode width
    }

    // second pass to add labels
    for insn in &mut instructions {
        if let Some(instruction) = &mut insn.instruction
            && jump_targets.remove(&insn.offset)
        {
            instruction.label = Some(format!("L_{:04X}", insn.offset));
        }
    }

    // TODO: what to do with unresolved labels?

    instructions
}
