//! Semantic actions for the calc grammar — the prl counterpart of parol's
//! `calc` example (`crates/parol/examples/calc`, now mirrored in
//! `D:\Source\parol\examples\calc`).
//!
//! The evaluation mirrors parol's `CalcGrammar` semantics step by step:
//! operator tables are parsed from token text via `TryFrom<&str>`, chained
//! assignments apply right-to-left, and the power operation is evaluated
//! right-associatively.

use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};

use prl_runtime::errors::{ParserError, Result};

use crate::grammar_trait::{
    AddOp, AssignItem, Assignment, BitwiseAnd, BitwiseOr, BitwiseShift, CalcGrammarTrait, Equality,
    Factor, FactorIdRef, FactorLogicalOr, FactorNegateFactor, FactorNumber, Id, LogicalAnd,
    LogicalOr, Mult, Power, Relational, Summ,
};

/// The value range for the supported calculations (parol: `DefinitionRange`).
pub type DefinitionRange = isize;

fn data_error(message: impl Into<String>) -> ParserError<'static> {
    ParserError::DataError(message.into())
}

/// Assignment operators (`=`, `+=`, `-=`, …) — parol's `assign_operator.rs`.
#[derive(Debug, Clone)]
pub enum AssignOperator {
    Assign,
    Plus,
    Minus,
    Mul,
    Div,
    Mod,
    ShiftLeft,
    ShiftRight,
    BitwiseAnd,
    BitwiseXOr,
    BitwiseOr,
}

impl Display for AssignOperator {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Assign => write!(f, "="),
            Self::Plus => write!(f, "+="),
            Self::Minus => write!(f, "-="),
            Self::Mul => write!(f, "*="),
            Self::Div => write!(f, "/="),
            Self::Mod => write!(f, "%="),
            Self::ShiftLeft => write!(f, "<<="),
            Self::ShiftRight => write!(f, ">>="),
            Self::BitwiseAnd => write!(f, "&="),
            Self::BitwiseXOr => write!(f, "^="),
            Self::BitwiseOr => write!(f, "|="),
        }
    }
}

// Parol's example uses `TryFrom<&str>` for the operator tables; keep the same
// shape (clippy would prefer `FromStr` here).
#[allow(clippy::try_from_instead_of_from_str)]
impl TryFrom<&str> for AssignOperator {
    type Error = ParserError<'static>;

    fn try_from(s: &str) -> Result<Self> {
        match s {
            "=" => Ok(Self::Assign),
            "+=" => Ok(Self::Plus),
            "-=" => Ok(Self::Minus),
            "*=" => Ok(Self::Mul),
            "/=" => Ok(Self::Div),
            "%=" => Ok(Self::Mod),
            "<<=" => Ok(Self::ShiftLeft),
            ">>=" => Ok(Self::ShiftRight),
            "&=" => Ok(Self::BitwiseAnd),
            "^=" => Ok(Self::BitwiseXOr),
            "|=" => Ok(Self::BitwiseOr),
            _ => Err(data_error(format!("Unexpected assignment operator {s}"))),
        }
    }
}

/// Binary operators — parol's `binary_operator.rs`.
#[derive(Debug, Clone)]
pub enum BinaryOperator {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    BitShl,
    BitShr,
    BitAnd,
    BitOr,
    LogAnd,
    LogOr,
}

impl Display for BinaryOperator {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Add => write!(f, "+"),
            Self::Sub => write!(f, "-"),
            Self::Mul => write!(f, "*"),
            Self::Div => write!(f, "/"),
            Self::Mod => write!(f, "%"),
            Self::Pow => write!(f, "**"),
            Self::Eq => write!(f, "=="),
            Self::Ne => write!(f, "!="),
            Self::Lt => write!(f, "<"),
            Self::Le => write!(f, "<="),
            Self::Gt => write!(f, ">"),
            Self::Ge => write!(f, ">="),
            Self::BitShl => write!(f, "<<"),
            Self::BitShr => write!(f, ">>"),
            Self::BitAnd => write!(f, "&"),
            Self::BitOr => write!(f, "|"),
            Self::LogAnd => write!(f, "&&"),
            Self::LogOr => write!(f, "||"),
        }
    }
}

#[allow(clippy::try_from_instead_of_from_str)]
impl TryFrom<&str> for BinaryOperator {
    type Error = ParserError<'static>;

    fn try_from(s: &str) -> Result<Self> {
        match s {
            "+" => Ok(Self::Add),
            "-" => Ok(Self::Sub),
            "*" => Ok(Self::Mul),
            "/" => Ok(Self::Div),
            "%" => Ok(Self::Mod),
            "**" => Ok(Self::Pow),
            "==" => Ok(Self::Eq),
            "!=" => Ok(Self::Ne),
            "<" => Ok(Self::Lt),
            "<=" => Ok(Self::Le),
            ">" => Ok(Self::Gt),
            ">=" => Ok(Self::Ge),
            "<<" => Ok(Self::BitShl),
            ">>" => Ok(Self::BitShr),
            "&" => Ok(Self::BitAnd),
            "|" => Ok(Self::BitOr),
            "&&" => Ok(Self::LogAnd),
            "||" => Ok(Self::LogOr),
            _ => Err(data_error(format!("Unexpected operator {s}"))),
        }
    }
}

/// Data structure that implements the semantic actions for our calc grammar.
#[derive(Debug, Default)]
pub struct CalcGrammar {
    pub calc_results: Vec<DefinitionRange>,
    pub env: BTreeMap<String, DefinitionRange>,
}

impl CalcGrammar {
    fn value(&self, id: &Id) -> Result<DefinitionRange> {
        self.env
            .get(id.id.text)
            .cloned()
            .ok_or_else(|| data_error(format!("value: undeclared variable '{}'", id.id.text)))
    }

    fn declare(&mut self, id: &str, _context: &str) {
        if !self.env.contains_key(id) {
            self.env.insert(id.to_owned(), 0);
        }
    }

    fn apply_assign_operation(
        lhs: &mut DefinitionRange,
        op: &AssignOperator,
        rhs: DefinitionRange,
        _context: &str,
    ) -> Result<DefinitionRange> {
        match op {
            AssignOperator::Assign => *lhs = rhs,
            AssignOperator::Plus => *lhs += rhs,
            AssignOperator::Minus => *lhs -= rhs,
            AssignOperator::Mul => *lhs *= rhs,
            AssignOperator::Div => {
                if rhs == 0 {
                    return Err(data_error("Division by zero detected!"));
                }
                *lhs /= rhs
            }
            AssignOperator::Mod => {
                if rhs == 0 {
                    return Err(data_error("Division by zero detected!"));
                }
                *lhs %= rhs
            }
            AssignOperator::ShiftLeft => *lhs <<= rhs,
            AssignOperator::ShiftRight => *lhs >>= rhs,
            AssignOperator::BitwiseAnd => *lhs &= rhs,
            AssignOperator::BitwiseXOr => *lhs ^= rhs,
            AssignOperator::BitwiseOr => *lhs |= rhs,
        }
        Ok(*lhs)
    }

    fn apply_binary_operation(
        lhs: DefinitionRange,
        op: &BinaryOperator,
        rhs: DefinitionRange,
        _context: &str,
    ) -> Result<DefinitionRange> {
        let result = match op {
            BinaryOperator::Add => lhs + rhs,
            BinaryOperator::Sub => lhs - rhs,
            BinaryOperator::Mul => lhs * rhs,
            BinaryOperator::Div => {
                if rhs == 0 {
                    return Err(data_error("Division by zero detected!"));
                }
                lhs / rhs
            }
            BinaryOperator::Mod => {
                if rhs == 0 {
                    return Err(data_error("Division by zero detected!"));
                }
                lhs % rhs
            }
            BinaryOperator::Pow => {
                let exponent: u32 = rhs.try_into().map_err(|_| {
                    data_error(format!("Exponent {rhs} can't be converted to u32!"))
                })?;
                lhs.pow(exponent)
            }
            BinaryOperator::Eq => (lhs == rhs) as DefinitionRange,
            BinaryOperator::Ne => (lhs != rhs) as DefinitionRange,
            BinaryOperator::Lt => (lhs < rhs) as DefinitionRange,
            BinaryOperator::Le => (lhs <= rhs) as DefinitionRange,
            BinaryOperator::Gt => (lhs > rhs) as DefinitionRange,
            BinaryOperator::Ge => (lhs >= rhs) as DefinitionRange,
            BinaryOperator::BitShl => lhs << rhs,
            BinaryOperator::BitShr => lhs >> rhs,
            BinaryOperator::BitAnd => lhs & rhs,
            BinaryOperator::BitOr => lhs | rhs,
            BinaryOperator::LogAnd => ((lhs != 0) && (rhs != 0)) as DefinitionRange,
            BinaryOperator::LogOr => ((lhs != 0) || (rhs != 0)) as DefinitionRange,
        };
        Ok(result)
    }

    fn process_calc(&mut self, calc: &crate::grammar_trait::Calc) -> Result<()> {
        // prl's list vectors arrive reversed w.r.t. source order — iterate in
        // reverse to process the instructions left-to-right, like parol does.
        calc.calc_list
            .iter()
            .rev()
            .try_for_each(|elem| self.process_calc_list(elem))
    }

    fn process_calc_list(&mut self, elem: &crate::grammar_trait::CalcList) -> Result<()> {
        self.process_instruction(&elem.instruction)
    }

    fn process_instruction(&mut self, insn: &crate::grammar_trait::Instruction) -> Result<()> {
        match insn {
            crate::grammar_trait::Instruction::Assignment(ins) => {
                self.process_assignment(&ins.assignment)
            }
            crate::grammar_trait::Instruction::LogicalOr(ins) => self
                .process_logical_or(&ins.logical_or)
                .map(|r| self.calc_results.push(r)),
        }
    }

    fn process_assignment(&mut self, assignment: &Assignment) -> Result<()> {
        let context = "process_assignment";
        let mut result = self.process_logical_or(&assignment.logical_or)?;
        // Assign from right to left (right associative). prl's list vector
        // is already reversed w.r.t. source order, so iterating it forward
        // applies the repeated assign items right-to-left — exactly parol's
        // `iter().rev()` over its source-ordered list; the mandatory
        // left-most item is applied last.
        for item in &assignment.assignment_list {
            result = self.apply_assign_item(&item.assign_item, result, context)?;
        }
        // The value of the left-most assignment is not collected — parol's
        // calc example behaves the same way.
        self.apply_assign_item(&assignment.assign_item, result, context)?;
        Ok(())
    }

    fn apply_assign_item(
        &mut self,
        assign_item: &AssignItem,
        rhs: DefinitionRange,
        context: &str,
    ) -> Result<DefinitionRange> {
        let id = assign_item.id.id.text;
        let op: AssignOperator = assign_item.assign_op.assign_op.text.try_into()?;
        self.declare(id, context);
        if let Some(var) = self.env.get_mut(id) {
            Self::apply_assign_operation(var, &op, rhs, context)
        } else {
            Err(data_error(format!("{context}: undeclared variable '{id}'")))
        }
    }

    fn process_logical_or(&mut self, logical_or: &LogicalOr) -> Result<DefinitionRange> {
        let context = "process_logical_or";
        let mut result = self.process_logical_and(&logical_or.logical_and)?;
        // prl's list vectors arrive reversed w.r.t. source order — restore it.
        for item in logical_or.logical_or_list.iter().rev() {
            let op: BinaryOperator = item.logical_or_op.logical_or_op.text.try_into()?;
            let next_operand = self.process_logical_and(&item.logical_and)?;
            result = Self::apply_binary_operation(result, &op, next_operand, context)?;
        }
        Ok(result)
    }

    fn process_logical_and(&mut self, logical_and: &LogicalAnd) -> Result<DefinitionRange> {
        let context = "process_logical_and";
        let mut result = self.process_bitwise_or(&logical_and.bitwise_or)?;
        for item in logical_and.logical_and_list.iter().rev() {
            let op: BinaryOperator = item.logical_and_op.logical_and_op.text.try_into()?;
            let next_operand = self.process_bitwise_or(&item.bitwise_or)?;
            result = Self::apply_binary_operation(result, &op, next_operand, context)?;
        }
        Ok(result)
    }

    fn process_bitwise_or(&mut self, bitwise_or: &BitwiseOr) -> Result<DefinitionRange> {
        let context = "process_bitwise_or";
        let mut result = self.process_bitwise_and(&bitwise_or.bitwise_and)?;
        for item in bitwise_or.bitwise_or_list.iter().rev() {
            let op: BinaryOperator = item.bitwise_or_op.bitwise_or_op.text.try_into()?;
            let next_operand = self.process_bitwise_and(&item.bitwise_and)?;
            result = Self::apply_binary_operation(result, &op, next_operand, context)?;
        }
        Ok(result)
    }

    fn process_bitwise_and(&mut self, bitwise_and: &BitwiseAnd) -> Result<DefinitionRange> {
        let context = "process_bitwise_and";
        let mut result = self.process_equality(&bitwise_and.equality)?;
        for item in bitwise_and.bitwise_and_list.iter().rev() {
            let op: BinaryOperator = item.bitwise_and_op.bitwise_and_op.text.try_into()?;
            let next_operand = self.process_equality(&item.equality)?;
            result = Self::apply_binary_operation(result, &op, next_operand, context)?;
        }
        Ok(result)
    }

    fn process_equality(&mut self, equality: &Equality) -> Result<DefinitionRange> {
        let context = "process_equality";
        let mut result = self.process_relational(&equality.relational)?;
        for item in equality.equality_list.iter().rev() {
            let op: BinaryOperator = item.equality_op.equality_op.text.try_into()?;
            let next_operand = self.process_relational(&item.relational)?;
            result = Self::apply_binary_operation(result, &op, next_operand, context)?;
        }
        Ok(result)
    }

    fn process_relational(&mut self, relational: &Relational) -> Result<DefinitionRange> {
        let context = "process_relational";
        let mut result = self.process_bitwise_shift(&relational.bitwise_shift)?;
        for item in relational.relational_list.iter().rev() {
            let op: BinaryOperator = item.relational_op.relational_op.text.try_into()?;
            let next_operand = self.process_bitwise_shift(&item.bitwise_shift)?;
            result = Self::apply_binary_operation(result, &op, next_operand, context)?;
        }
        Ok(result)
    }

    fn process_bitwise_shift(&mut self, bitwise_shift: &BitwiseShift) -> Result<DefinitionRange> {
        let context = "process_bitwise_shift";
        let mut result = self.process_sum(&bitwise_shift.summ)?;
        for item in bitwise_shift.bitwise_shift_list.iter().rev() {
            let op: BinaryOperator = item.bitwise_shift_op.bitwise_shift_op.text.try_into()?;
            let next_operand = self.process_sum(&item.summ)?;
            result = Self::apply_binary_operation(result, &op, next_operand, context)?;
        }
        Ok(result)
    }

    fn process_sum(&mut self, summ: &Summ) -> Result<DefinitionRange> {
        let context = "process_sum";
        let mut result = self.process_mult(&summ.mult)?;
        for item in summ.summ_list.iter().rev() {
            let op: BinaryOperator = match &item.add_op {
                AddOp::Plus(plus) => plus.plus.plus.text.try_into(),
                AddOp::Minus(minus) => minus.minus.minus.text.try_into(),
            }?;
            let next_operand = self.process_mult(&item.mult)?;
            result = Self::apply_binary_operation(result, &op, next_operand, context)?;
        }
        Ok(result)
    }

    fn process_mult(&mut self, mult: &Mult) -> Result<DefinitionRange> {
        let context = "process_mult";
        let mut result = self.process_power(&mult.power)?;
        for item in mult.mult_list.iter().rev() {
            let op: BinaryOperator = item.mult_op.mult_op.text.try_into()?;
            let next_operand = self.process_power(&item.power)?;
            result = Self::apply_binary_operation(result, &op, next_operand, context)?;
        }
        Ok(result)
    }

    fn process_power(&mut self, power: &Power) -> Result<DefinitionRange> {
        let context = "process_power";
        let op = BinaryOperator::Pow;
        // Calculate from right to left (power operation is right associative).
        // prl's list vector already arrives reversed w.r.t. source order, so
        // iterating it forward reproduces parol's `power_list.iter().rev()`.
        let result: isize = power.power_list.iter().try_fold(1, |acc, f| {
            let val = self.process_factor(&f.factor)?;
            Self::apply_binary_operation(val, &op, acc, context)
        })?;
        Self::apply_binary_operation(self.process_factor(&power.factor)?, &op, result, context)
    }

    fn process_factor(&mut self, factor: &Factor) -> Result<DefinitionRange> {
        match factor {
            Factor::Number(FactorNumber { number, .. }) => Ok(number.number),
            Factor::IdRef(FactorIdRef { id_ref, .. }) => self.value(&id_ref.id),
            Factor::NegateFactor(FactorNegateFactor { factor, .. }) => {
                Ok(-(self.process_factor(factor)?))
            }
            Factor::LogicalOr(FactorLogicalOr { logical_or, .. }) => {
                self.process_logical_or(logical_or)
            }
        }
    }
}

impl Display for CalcGrammar {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Unassigned results\n{}",
            self.calc_results
                .iter()
                .rev()
                .map(|e| format!("{e}"))
                .collect::<Vec<String>>()
                .join("\n")
        )?;
        writeln!(
            f,
            "\nEnv\n{}",
            self.env
                .iter()
                .map(|(i, v)| format!("{i} = {v}"))
                .collect::<Vec<String>>()
                .join("\n")
        )
    }
}

impl<'t> CalcGrammarTrait<'t> for CalcGrammar {
    /// Semantic action for non-terminal 'Calc'
    fn calc(&mut self, arg: &crate::grammar_trait::Calc<'t>) -> Result<()> {
        self.process_calc(arg)?;
        Ok(())
    }
}
