//! Engine glue for the text functions: sprintf/fprintf, num2str/mat2str and the
//! everyday string helpers. Character rows travel as `Value::Text`, cells as
//! `Array::Cell` of character arrays.
use super::container_values::CellArrayIntoValue;
use super::{
    Engine, Execution, Value,
    text_format::{self as tf, Item, MAX_TEXT},
};
use crate::{
    Array, CellArray, CharacterRow, LogicalMatrix, Matrix, Result, StringArray,
    script_containers::MAX_CHARACTER_UNITS,
};
use std::borrow::Cow;
use std::sync::Arc;

mod num2cell;
pub(super) use num2cell::{dense_num2cell, sparse_num2cell};

const NAMES: &[&str] = &[
    "sprintf",
    "fprintf",
    "num2str",
    "int2str",
    "mat2str",
    "strcat",
    "strsplit",
    "strjoin",
    "strrep",
    "strtrim",
    "deblank",
    "upper",
    "lower",
    "strcmp",
    "strcmpi",
    "strncmp",
    "strncmpi",
    "strfind",
    "num2cell",
    "iscellstr",
    "blanks",
    "fliplr",
];

pub fn handles(name: &str) -> bool {
    NAMES.contains(&name)
}

const MAX_PIECES: usize = 65536;

/// Trailing ASCII whitespace `strcat` documents: space, tab, VT, FF, LF, CR.
pub(super) fn is_strcat_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

fn strcat_append(units: &mut Vec<u16>, part: impl Iterator<Item = u16>) -> Result<()> {
    units.extend(part.take(MAX_CHARACTER_UNITS + 1 - units.len()));
    CharacterRow::checked_len(1, units.len())?;
    Ok(())
}

/// `deblank` removes that whitespace and NUL.
fn is_white(c: char) -> bool {
    c == '\0' || is_strcat_space(c)
}

/// Whitespace removed by `strtrim` and default `strip`.
/// MathWorks removes Unicode whitespace except the significant characters
/// char(133), char(160), char(8199) and char(8239).
pub(super) fn is_trimmed_whitespace(c: char) -> bool {
    c.is_whitespace() && !matches!(c, '\u{85}' | '\u{a0}' | '\u{2007}' | '\u{202f}')
}

/// A string-like operand: one character row, or the strings of a cell
/// (`None` marks a non-character cell element).
enum Operand {
    Text(String),
    Cell {
        rows: usize,
        cols: usize,
        items: Vec<Option<String>>,
    },
    Other,
}

impl Engine {
    pub(super) fn text_format_call(
        &mut self,
        name: &str,
        args: Vec<Value>,
        out: &mut Execution,
    ) -> Result<Option<Value>> {
        if !NAMES.contains(&name) {
            return Ok(None);
        }
        if name == "fliplr" {
            return self.fliplr_text(&args);
        }
        // Fast path for the hot scalar num2str(x) call (no custom format or precision).
        if name == "num2str"
            && let [Value::Matrix(m)] = args.as_slice()
            && m.rows() == 1
            && m.cols() == 1
        {
            self.check_cancel()?;
            return Ok(Some(Value::Text(tf::num2str_scalar(m.data()[0], None))));
        }
        // These operations understand character-array shape. Do not pass their
        // input through the row-only UTF-8 argument conversion.
        if let Some(Value::Container(Array::Character(chars))) = args.first() {
            self.check_cancel()?;
            match name {
                "num2str" | "int2str" => return self.num2str_call(name, &args).map(Some),
                "mat2str" => return self.mat2str_call(&args).map(Some),
                "deblank" if !chars.is_text_row() => {
                    return self.deblank_call(&args).map(Some);
                }
                "strsplit" if chars.is_text_row() => {
                    return strsplit_chars_call(self, chars, &args[1..]).map(Some);
                }
                _ => {}
            }
        }
        super::character_values::preflight_text_arguments(self, &args)?;
        let args = self.text_arguments(args)?;
        self.check_cancel()?;
        let value = match name {
            "sprintf" => {
                let items = self.format_arguments("sprintf", &args)?;
                let text = tf::format_items(
                    "sprintf",
                    &self.format_text("sprintf", &args)?,
                    &items,
                    &self.cancel,
                )?;
                Value::Text(text)
            }
            "fprintf" => self.fprintf_call(&args, out)?,
            "num2str" | "int2str" => self.num2str_call(name, &args)?,
            "mat2str" => self.mat2str_call(&args)?,
            "strcat" => self.strcat_call(args)?,
            "strsplit" => self.strsplit_call(&args)?,
            "strjoin" => self.strjoin_call(&args)?,
            "strrep" => self.strrep_call(&args)?,
            "strtrim" => self.map_strings(name, &args, |s| {
                s.trim_matches(is_trimmed_whitespace).to_owned()
            })?,
            "deblank" => {
                self.map_strings(name, &args, |s| s.trim_end_matches(is_white).to_owned())?
            }
            "upper" => self.map_case(&args, true)?,
            "lower" => self.map_case(&args, false)?,
            "strcmp" | "strcmpi" | "strncmp" | "strncmpi" => self.strcmp_call(name, &args)?,
            "strfind" => self.strfind_call(&args)?,
            "num2cell" => self.num2cell_call(&args)?,
            "iscellstr" => {
                let [value] = args.as_slice() else {
                    return Err("iscellstr requires exactly one input".into());
                };
                let answer = match value {
                    Value::Container(Array::Cell(c)) => {
                        let mut all = true;
                        for i in 0..c.len() {
                            if i.is_multiple_of(1024) {
                                self.check_cancel()?;
                            }
                            if !matches!(c.get_linear(i)?.as_ref(), Array::Character(_)) {
                                all = false;
                                break;
                            }
                        }
                        all
                    }
                    _ => false,
                };
                Value::Logical(LogicalMatrix::scalar(answer))
            }
            "blanks" => {
                let [Value::Matrix(m)] = args.as_slice() else {
                    return Err("blanks requires one nonnegative integer".into());
                };
                let n = m.as_scalar()?;
                if !(0. ..=65536.).contains(&n) || n.fract() != 0. {
                    return Err("blanks: N must be an integer in 0..65536".into());
                }
                // Value::Text("") is stored as 0-by-0. blanks(0) is a 1-by-0 row.
                if n == 0. {
                    Value::Container(
                        CharacterRow::from_column_major(1, 0, Vec::new(), &self.cancel)?.into(),
                    )
                } else {
                    Value::Text(" ".repeat(n as usize))
                }
            }
            _ => unreachable!("NAMES and the match above agree"),
        };
        Ok(Some(value))
    }

    // ---- sprintf / fprintf --------------------------------------------------

    fn format_text(&self, who: &str, args: &[Value]) -> Result<String> {
        match args.first() {
            Some(Value::Text(s)) => Ok(s.clone()),
            Some(Value::Container(Array::Str(s))) if s.len() == 1 => s.data()[0]
                .as_ref()
                .map(|t| t.to_string())
                .ok_or_else(|| format!("{who}: format cannot be missing")),
            _ => Err(format!("{who}: format must be a character row")),
        }
    }

    fn format_arguments(&self, who: &str, args: &[Value]) -> Result<Vec<Item>> {
        // Count every argument from its shape before copying any of them.
        let (mut count, mut size) = (0usize, 0usize);
        for value in args.iter().skip(1) {
            let (items, units) = match value {
                Value::Matrix(m) => (m.len(), m.len()),
                Value::Logical(m) => (m.len(), m.len()),
                Value::Complex(m) => (m.len(), m.len()),
                Value::Text(s) => (1, s.len()),
                Value::Container(Array::Str(s)) => {
                    let mut bytes = 0usize;
                    for item in s.data() {
                        let Some(text) = item else {
                            return Err(format!("{who}: missing string values are not supported"));
                        };
                        bytes = bytes.saturating_add(text.len());
                    }
                    (s.len(), bytes.saturating_add(s.len()))
                }
                Value::Container(Array::Cell(_)) => {
                    return Err(format!("{who}: cell array arguments are not supported yet"));
                }
                _ => return Err(format!("{who}: unsupported argument type")),
            };
            count += items;
            size = size.saturating_add(units);
        }
        if size > 4 * MAX_TEXT {
            return Err(format!("{who}: too many arguments"));
        }
        let mut items = Vec::with_capacity(count);
        for value in args.iter().skip(1) {
            self.check_cancel()?;
            match value {
                Value::Matrix(m) => items.extend(m.data().iter().map(|&v| Item::Num(v))),
                Value::Logical(m) => {
                    items.extend(m.data().iter().map(|&v| Item::Num(f64::from(v))))
                }
                // Numeric conversions print only the real part of a complex value.
                Value::Complex(m) => items.extend(m.data().iter().map(|z| Item::Num(z.re))),
                Value::Text(s) => items.push(Item::Str(s.chars().collect())),
                Value::Container(Array::Str(s)) => {
                    for (i, item) in s.data().iter().enumerate() {
                        if i.is_multiple_of(1024) {
                            self.check_cancel()?;
                        }
                        let text = item.as_ref().expect("missing checked above");
                        items.push(Item::Str(text.chars().collect()));
                    }
                }
                _ => unreachable!("argument types checked above"),
            }
        }
        Ok(items)
    }

    /// Write text to the command window. A trailing partial line is held back so
    /// the next output continues on it.
    pub(super) fn print_text(&mut self, out: &mut Execution, text: &str) -> Result<()> {
        let mut lines = text.split('\n');
        let tail = lines.next_back().unwrap_or("");
        for line in lines {
            self.emit(out, line.to_owned())?;
        }
        self.hold_output(tail)
    }

    fn fprintf_call(&mut self, args: &[Value], out: &mut Execution) -> Result<Value> {
        let mut file = None;
        let mut error_stream = false;
        let skip = match args.first() {
            Some(Value::Matrix(m)) if m.len() == 1 => {
                let fid = m.data()[0];
                error_stream = fid == 2.;
                if fid != 1. && fid != 2. {
                    file = Some(fid);
                }
                1
            }
            Some(Value::Text(_)) => 0,
            Some(Value::Container(Array::Str(s))) if s.len() == 1 => 0,
            _ => return Err("fprintf: format must be a character row".into()),
        };
        let args = &args[skip..];
        let text = {
            let items = self.format_arguments("fprintf", args)?;
            tf::format_items(
                "fprintf",
                &self.format_text("fprintf", args)?,
                &items,
                &self.cancel,
            )?
        };
        if let Some(fid) = file {
            return Ok(Value::Matrix(Matrix::scalar(
                self.fileio_write_text(fid, &text)? as f64,
            )));
        }
        // A host with an error stream (the CLI) writes file id 2 there.
        if !(error_stream && self.hostio_write_error(&text)?) {
            self.print_text(out, &text)?;
        }
        Ok(Value::Matrix(Matrix::scalar(text.len() as f64)))
    }

    // ---- num2str / mat2str --------------------------------------------------

    fn char_rows(&self, lines: Vec<String>) -> Result<Value> {
        if lines.len() == 1 {
            return Ok(Value::Text(lines.into_iter().next().unwrap()));
        }
        let rows = lines.len();
        let cols = lines.first().map_or(0, |l| l.chars().count());
        if rows
            .checked_mul(cols)
            .is_none_or(|n| n > MAX_CHARACTER_UNITS)
        {
            return Err(format!(
                "text result exceeds {MAX_CHARACTER_UNITS} characters"
            ));
        }
        let mut units = vec![0u16; rows * cols];
        for (r, line) in lines.iter().enumerate() {
            for (c, ch) in line.chars().enumerate() {
                units[c * rows + r] = u16::try_from(u32::from(ch)).unwrap_or(u16::from(b'?'));
            }
        }
        Ok(Value::Container(
            CharacterRow::from_column_major(rows, cols, units, &self.cancel)?.into(),
        ))
    }

    fn num2str_call(&mut self, name: &str, args: &[Value]) -> Result<Value> {
        let (x, option) = match args {
            [x] => (x, None),
            [x, option] if name == "num2str" => (x, Some(option)),
            _ => return Err(format!("{name}: wrong number of input arguments")),
        };
        // MATLAB's int2str formats character codes ('ab' gives '97  98'); num2str returns text as is.
        if name == "int2str" {
            let codes = match x {
                Value::Text(s) => {
                    let units: Vec<f64> = s.encode_utf16().map(f64::from).collect();
                    Some(Matrix::from_column_vec(1, units.len(), units)?)
                }
                Value::Container(Array::Character(c)) => {
                    let units = c.units().iter().map(|&u| f64::from(u)).collect();
                    Some(Matrix::from_column_vec(c.rows(), c.cols(), units)?)
                }
                _ => None,
            };
            if let Some(m) = codes {
                return self.num2str_call(name, &[Value::Matrix(m)]);
            }
        }
        if matches!(x, Value::Text(_) | Value::Container(Array::Character(_))) {
            return Ok(x.clone());
        }
        let precision = match option {
            None => None,
            Some(Value::Text(_)) => None,
            Some(Value::Matrix(m)) if m.len() == 1 => {
                let p = m.data()[0];
                if !(0. ..=64.).contains(&p) || p.fract() != 0. {
                    return Err("num2str: precision must be an integer in 0..64".into());
                }
                Some(p as usize)
            }
            Some(_) => {
                return Err("num2str: second argument must be a precision or a format".into());
            }
        };
        let custom = match option {
            Some(Value::Text(f)) => Some(f.as_str()),
            _ => None,
        };
        let (rows, cols) = match x {
            Value::Matrix(m) => (m.rows(), m.cols()),
            Value::Logical(m) => (m.rows(), m.cols()),
            Value::Complex(_) if custom.is_some() => {
                return Err("num2str: complex input with a format is not supported yet".into());
            }
            Value::Complex(m) => (m.rows(), m.cols()),
            _ => {
                return Err(format!(
                    "{name}: input must be numeric, logical or character"
                ));
            }
        };
        if rows * cols == 0 {
            return Ok(Value::Text(String::new()));
        }
        // Scalar fast path when no custom format string is supplied.
        if custom.is_none() && rows == 1 && cols == 1 {
            match x {
                Value::Matrix(m) => {
                    let mut v = m.data()[0];
                    if name == "int2str" {
                        v = v.round();
                    }
                    return Ok(Value::Text(tf::num2str_scalar(v, precision)));
                }
                Value::Logical(m) => {
                    return Ok(Value::Text(tf::num2str_scalar(
                        f64::from(m.data()[0]),
                        precision,
                    )));
                }
                _ => {}
            }
        }
        // Bound the work before copying the data: a custom format through its
        // repeated row format, the default formats (at least one character per
        // element) through the character limit.
        let custom_row = match custom {
            Some(f) => Some(tf::row_format(f, rows, cols)?),
            None if rows * cols > MAX_CHARACTER_UNITS => {
                return Err(format!(
                    "{name}: result exceeds {MAX_CHARACTER_UNITS} characters"
                ));
            }
            None => None,
        };
        let data: Cow<'_, [f64]> = match x {
            Value::Matrix(m) if name == "int2str" => {
                Cow::Owned(m.data().iter().map(|v| v.round()).collect())
            }
            Value::Matrix(m) => Cow::Borrowed(m.data()),
            Value::Logical(m) => Cow::Owned(m.data().iter().map(|&v| f64::from(v)).collect()),
            Value::Complex(m) => {
                let parts: Vec<(f64, f64)> = m.data().iter().map(|z| (z.re, z.im)).collect();
                let lines = tf::num2str_complex(&parts, rows, cols, precision, &self.cancel)?;
                return self.char_rows(lines);
            }
            _ => unreachable!("checked above"),
        };
        let row = match custom_row {
            Some(row) => row,
            None => tf::row_format(&tf::num2str_format(&data, precision), rows, cols)?,
        };
        let lines = tf::num2str_rows(&data, rows, cols, &row, &self.cancel)?;
        self.char_rows(lines)
    }

    fn mat2str_call(&mut self, args: &[Value]) -> Result<Value> {
        let (x, precision) = match args {
            [x] => (x, 15usize),
            [x, Value::Matrix(m)] if m.len() == 1 => {
                let p = m.data()[0];
                if !(1. ..=64.).contains(&p) || p.fract() != 0. {
                    return Err("mat2str: precision must be an integer in 1..64".into());
                }
                (x, p as usize)
            }
            [
                _,
                Value::Text(_) | Value::QuotedString(_) | Value::Container(Array::Character(_)),
            ] => {
                return Err("mat2str: the 'class' option is not supported yet".into());
            }
            _ => return Err("mat2str: expected an array and an optional precision".into()),
        };
        if let Value::Text(s) = x {
            return Ok(Value::Text(format!("'{}'", s.replace('\'', "''"))));
        }
        if let Value::Container(Array::Character(chars)) = x {
            return self.mat2str_chars(chars);
        }
        let (rows, cols) = match x {
            Value::Matrix(m) => (m.rows(), m.cols()),
            Value::Logical(m) => (m.rows(), m.cols()),
            Value::Complex(m) => (m.rows(), m.cols()),
            _ => return Err("mat2str: input must be numeric, logical or character".into()),
        };
        if (rows, cols) == (0, 0) {
            return Ok(Value::Text("[]".into()));
        }
        if rows * cols == 0 {
            return Ok(Value::Text(format!("zeros({rows},{cols})")));
        }
        let element = |index: usize| -> String {
            match x {
                Value::Matrix(m) => tf::mat2str_real(m.data()[index], precision),
                Value::Logical(m) => (if m.data()[index] != 0 {
                    "true"
                } else {
                    "false"
                })
                .into(),
                Value::Complex(m) => {
                    let z = m.data()[index];
                    tf::mat2str_complex(z.re, z.im, precision)
                }
                _ => unreachable!(),
            }
        };
        let mut text = String::new();
        if rows * cols > 1 {
            text.push('[');
        }
        for r in 0..rows {
            if r % 256 == 0 {
                self.check_cancel()?;
            }
            if r > 0 {
                text.push(';');
            }
            for c in 0..cols {
                if c > 0 {
                    text.push(' ');
                }
                text.push_str(&element(c * rows + r));
            }
            if text.len() > MAX_TEXT {
                return Err("mat2str: result exceeds 2 MiB".into());
            }
        }
        if rows * cols > 1 {
            text.push(']');
        }
        Ok(Value::Text(text))
    }

    // ---- string helpers -----------------------------------------------------

    fn mat2str_chars(&self, chars: &CharacterRow) -> Result<Value> {
        if chars.units().is_empty() {
            return Ok(Value::Text("''".into()));
        }
        let mut text = String::new();
        if chars.rows() > 1 {
            text.push('[');
        }
        for r in 0..chars.rows() {
            self.check_cancel()?;
            if r > 0 {
                text.push(';');
            }
            text.push('\'');
            let row = (0..chars.cols()).map(|c| chars.units()[c * chars.rows() + r]);
            for (i, ch) in char::decode_utf16(row).enumerate() {
                if i.is_multiple_of(1024) {
                    self.check_cancel()?;
                }
                let ch =
                    ch.map_err(|_| "mat2str: character row contains an unpaired UTF-16 surrogate")?;
                text.push(ch);
                if ch == '\'' {
                    text.push(ch);
                }
            }
            text.push('\'');
            if text.len() > MAX_TEXT {
                return Err("mat2str: result exceeds 2 MiB".into());
            }
        }
        if chars.rows() > 1 {
            text.push(']');
        }
        Ok(Value::Text(text))
    }

    fn deblank_call(&self, args: &[Value]) -> Result<Value> {
        let [Value::Container(Array::Character(chars))] = args else {
            return Err("deblank requires exactly one input".into());
        };
        let rows = chars.rows();
        let mut cols = chars.cols();
        while cols > 0 {
            self.check_cancel()?;
            if chars.units()[(cols - 1) * rows..cols * rows]
                .iter()
                .any(|&unit| !matches!(unit, 0 | 9..=13 | 32))
            {
                break;
            }
            cols -= 1;
        }
        if cols == chars.cols() {
            return Ok(args[0].clone());
        }
        Ok(Value::Container(
            CharacterRow::from_column_major(
                rows,
                cols,
                chars.units()[..rows * cols].to_vec(),
                &self.cancel,
            )?
            .into(),
        ))
    }

    fn string_array(&self, s: &str) -> Result<Array> {
        Ok(CharacterRow::from_text(s, &self.cancel)?.into())
    }

    fn cell_value(&self, rows: usize, cols: usize, items: Vec<Array>) -> Result<Value> {
        // A plain `collect` reuses the larger `Array` buffer, and the cell
        // constructor rejects a capacity above its slot limit.
        let mut slots = Vec::with_capacity(items.len());
        slots.extend(items.into_iter().map(Arc::new));
        Ok(CellArray::from_shared(rows, cols, slots, &self.cancel)?.into_array_value())
    }

    fn cell_strings(&self, who: &str, c: &CellArray) -> Result<Vec<Option<String>>> {
        let mut items = Vec::with_capacity(c.len());
        for i in 0..c.len() {
            if i.is_multiple_of(1024) {
                self.check_cancel()?;
            }
            items.push(match c.get_linear(i)?.as_ref() {
                Array::Character(a) => {
                    Some(a.to_utf8(&self.cancel).map_err(|e| format!("{who}: {e}"))?)
                }
                _ => None,
            });
        }
        Ok(items)
    }

    fn operand(&self, who: &str, v: &Value) -> Result<Operand> {
        Ok(match v {
            Value::Text(s) => Operand::Text(s.clone()),
            Value::Container(Array::Cell(c)) => Operand::Cell {
                rows: c.rows(),
                cols: c.cols(),
                items: self.cell_strings(who, c)?,
            },
            _ => Operand::Other,
        })
    }

    /// `operand` of a comparison, which also reads strings: a missing string is
    /// `None` and equals nothing.
    fn compared_operand(&self, who: &str, v: &Value) -> Result<Operand> {
        let text = |s: &StringArray| s.data()[0].as_deref().map(str::to_owned);
        Ok(match v {
            Value::QuotedString(s) => Operand::Text(s.clone()),
            Value::Container(Array::Str(s)) => Operand::Cell {
                rows: s.rows(),
                cols: s.cols(),
                items: s
                    .data()
                    .iter()
                    .map(|s| s.as_deref().map(str::to_owned))
                    .collect(),
            },
            Value::Container(Array::Cell(c)) => {
                let mut items = self.cell_strings(who, c)?;
                for (i, item) in items.iter_mut().enumerate() {
                    if let Array::Str(s) = c.get_linear(i)?.as_ref()
                        && s.len() == 1
                    {
                        *item = text(s);
                    }
                }
                Operand::Cell {
                    rows: c.rows(),
                    cols: c.cols(),
                    items,
                }
            }
            _ => self.operand(who, v)?,
        })
    }

    /// Apply `f` to a character row, or to every string of a cell.
    fn map_strings(&self, who: &str, args: &[Value], f: impl Fn(&str) -> String) -> Result<Value> {
        let [value] = args else {
            return Err(format!("{who} requires exactly one input"));
        };
        match self.operand(who, value)? {
            Operand::Text(s) => Ok(Value::Text(f(&s))),
            Operand::Cell { rows, cols, items } => {
                let mut mapped = Vec::with_capacity(items.len());
                for item in items {
                    let Some(s) = item else {
                        return Err(format!(
                            "{who}: input must be a string or cell array of strings"
                        ));
                    };
                    mapped.push(self.string_array(&f(&s))?);
                }
                self.cell_value(rows, cols, mapped)
            }
            Operand::Other => Err(format!(
                "{who}: input must be a string or cell array of strings"
            )),
        }
    }

    fn map_case(&self, args: &[Value], upper: bool) -> Result<Value> {
        let who = if upper { "upper" } else { "lower" };
        match args {
            [Value::Text(_) | Value::Container(Array::Cell(_))] => {
                self.map_strings(who, args, |s| {
                    if upper {
                        s.to_uppercase()
                    } else {
                        s.to_lowercase()
                    }
                })
            }
            [other] => Ok(other.clone()),
            _ => Err(format!("{who} requires exactly one input")),
        }
    }

    fn fliplr_text(&self, args: &[Value]) -> Result<Option<Value>> {
        match args {
            [Value::Text(s)] => Ok(Some(Value::Text(s.chars().rev().collect()))),
            [Value::Container(Array::Character(c))] if c.rows() <= 1 => {
                let units: Vec<u16> = c.units().iter().rev().copied().collect();
                Ok(Some(Value::Container(
                    CharacterRow::from_column_major(c.rows(), c.cols(), units, &self.cancel)?
                        .into(),
                )))
            }
            _ => Ok(None),
        }
    }

    fn strcat_call(&self, mut args: Vec<Value>) -> Result<Value> {
        if args.is_empty() {
            return Err("strcat requires at least one input".into());
        }
        let any_cell = args
            .iter()
            .any(|a| matches!(a, Value::Container(Array::Cell(_))));
        let mut shape = None;
        for a in &mut args {
            self.check_cancel()?;
            let size = match a {
                Value::Text(text) => {
                    text.truncate(text.trim_end_matches(is_strcat_space).len());
                    None
                }
                Value::Container(Array::Character(chars)) if !chars.is_nd() => {
                    (!(any_cell && chars.rows() == 0)).then(|| (chars.rows(), 1))
                }
                Value::Container(Array::Cell(cell)) => {
                    (cell.len() != 1).then(|| (cell.rows(), cell.cols()))
                }
                _ => return Err("strcat: inputs must be strings or cell arrays of strings".into()),
            };
            if let Some(size) = size {
                if shape.is_some_and(|old| old != size) {
                    return Err(
                        "strcat: nonscalar inputs must have matching text dimensions".into(),
                    );
                }
                shape = Some(size);
            }
        }
        if shape.is_none() && !any_cell {
            let mut text = String::new();
            for a in &args {
                if let Value::Text(s) = a {
                    if s.len() > MAX_TEXT - text.len() {
                        return Err("strcat: result exceeds 2 MiB".into());
                    }
                    text.push_str(s);
                }
            }
            return Ok(Value::Text(text));
        }
        let (rows, cols) = shape.unwrap_or((1, 1));
        let count = rows * cols;
        self.preflight_elements(count)?;
        let mut result = Vec::with_capacity(count);
        let mut total_units = 0usize;
        for i in 0..count {
            self.check_cancel()?;
            let mut units = Vec::new();
            for a in &args {
                match a {
                    Value::Text(s) => strcat_append(&mut units, s.encode_utf16())?,
                    Value::Container(Array::Character(chars)) => {
                        if chars.rows() == 0 {
                            continue;
                        }
                        let row = chars.units().iter().skip(i).step_by(rows).copied();
                        let len = row.clone().rposition(|unit| {
                            unit > 0x7f || !is_strcat_space(char::from(unit as u8))
                        });
                        strcat_append(&mut units, row.take(len.map_or(0, |last| last + 1)))?;
                    }
                    Value::Container(Array::Cell(cell)) => {
                        let index = if cell.len() == 1 { 0 } else { i };
                        let Array::Character(chars) = cell.get_linear(index)?.as_ref() else {
                            return Err("strcat: cell elements must be strings".into());
                        };
                        if !chars.is_text_row() {
                            return Err("strcat: cell elements must be character rows".into());
                        }
                        strcat_append(&mut units, chars.units().iter().copied())?;
                    }
                    _ => unreachable!(),
                }
            }
            let width = units.len();
            if !any_cell {
                CharacterRow::checked_len(rows, width)?;
            }
            total_units += width;
            self.preflight_elements(count + total_units.div_ceil(4))?;
            if units.capacity() > MAX_CHARACTER_UNITS {
                units = units.into_boxed_slice().into_vec();
            }
            let height = usize::from(!any_cell || width != 0);
            result.push(CharacterRow::from_column_major(
                height,
                width,
                units,
                &self.cancel,
            )?);
        }
        if any_cell {
            self.cell_value(
                rows,
                cols,
                result.into_iter().map(Array::Character).collect(),
            )
        } else {
            self.character_blocks(result.into_iter().map(|row| vec![row]).collect(), true)
        }
    }

    fn strsplit_call(&self, args: &[Value]) -> Result<Value> {
        let Some(Value::Text(s)) = args.first() else {
            return Err("strsplit: first argument must be a character row".into());
        };
        let (delimiters, collapse) = strsplit_options(self, &args[1..])?;
        strsplit_str(self, s, &delimiters, collapse)
    }

    fn strjoin_call(&self, args: &[Value]) -> Result<Value> {
        let (cell, delimiter) = match args {
            [c] => (c, " ".to_owned()),
            [c, Value::Text(d)] => (c, tf::unescape(d)),
            // One delimiter per gap: the string form takes the list.
            [c @ Value::Container(Array::Cell(_)), list] => {
                let texts = super::string_class::value(self.str_convert(c)?);
                let joined = self.str_join("strjoin", &[texts, list.clone()])?;
                return Ok(match joined {
                    Value::QuotedString(text) => Value::Text(text),
                    other => other,
                });
            }
            _ => return Err("strjoin requires a cell array and an optional delimiter".into()),
        };
        let Value::Container(Array::Cell(c)) = cell else {
            return Err("strjoin: first argument must be a cell array of strings".into());
        };
        let mut text = String::new();
        for (i, item) in self.cell_strings("strjoin", c)?.into_iter().enumerate() {
            let Some(s) = item else {
                return Err("strjoin: first argument must be a cell array of strings".into());
            };
            if i > 0 {
                text.push_str(&delimiter);
            }
            text.push_str(&s);
            if text.len() > MAX_TEXT {
                return Err("strjoin: result exceeds 2 MiB".into());
            }
        }
        Ok(Value::Text(text))
    }

    fn strrep_call(&self, args: &[Value]) -> Result<Value> {
        let [subject, Value::Text(old), Value::Text(new)] = args else {
            return Err("strrep requires a string or cell array and two character rows".into());
        };
        // MATLAB replaces overlapping matches too: every match start emits `new`,
        // and characters covered by any match are dropped ('aaa','aa' -> 2 matches).
        let replace = |s: &str| -> Result<String> {
            if old.is_empty() {
                return Ok(s.to_owned());
            }
            // The existing result bound includes the entire input. Reject
            // oversized host text before buffering every overlapping match.
            if s.len() > MAX_TEXT {
                return Err("strrep: result exceeds 2 MiB".into());
            }
            let mut starts = Vec::new();
            let mut from = 0;
            while let Some(found) = s[from..].find(old.as_str()) {
                if starts.len() % 1024 == 0 {
                    self.check_cancel()?;
                }
                let at = from + found;
                starts.push(at);
                from = at + s[at..].chars().next().map_or(1, char::len_utf8);
            }
            if starts
                .len()
                .checked_mul(new.len())
                .and_then(|n| n.checked_add(s.len()))
                .is_none_or(|n| n > MAX_TEXT)
            {
                return Err("strrep: result exceeds 2 MiB".into());
            }
            let mut text = String::with_capacity(s.len());
            let mut copied = 0;
            for at in starts {
                if at > copied {
                    text.push_str(&s[copied..at]);
                }
                text.push_str(new);
                copied = copied.max(at + old.len());
            }
            text.push_str(&s[copied..]);
            Ok(text)
        };
        match subject {
            Value::Text(s) => Ok(Value::Text(replace(s)?)),
            Value::Container(Array::Cell(cell)) => {
                let items = self.cell_strings("strrep", cell)?;
                let mut mapped = Vec::with_capacity(items.len());
                for item in items {
                    let Some(s) = item else {
                        return Err("strrep: cell elements must be strings".into());
                    };
                    mapped.push(self.string_array(&replace(&s)?)?);
                }
                self.cell_value(cell.rows(), cell.cols(), mapped)
            }
            _ => Err("strrep: first argument must be a string or cell array of strings".into()),
        }
    }

    fn strcmp_call(&self, name: &str, args: &[Value]) -> Result<Value> {
        let limited = name.starts_with("strn");
        let insensitive = name.ends_with('i');
        let (a, b, n) = match (limited, args) {
            (false, [a, b]) => (a, b, None),
            (true, [a, b, Value::Matrix(n)]) if n.len() == 1 => {
                let n = n.data()[0];
                if !(0. ..=1e9).contains(&n) || n.fract() != 0. {
                    return Err(format!("{name}: N must be a nonnegative integer"));
                }
                (a, b, Some(n as usize))
            }
            _ => {
                return Err(format!(
                    "{name} requires {} inputs",
                    if limited { "three" } else { "two" }
                ));
            }
        };
        let same = |x: &Option<String>, y: &Option<String>| -> bool {
            let (Some(x), Some(y)) = (x, y) else {
                return false;
            };
            let (x, y) = if insensitive {
                (x.to_lowercase(), y.to_lowercase())
            } else {
                (x.clone(), y.clone())
            };
            // strncmp compares the first N UTF-16 units of each string; a string
            // shorter than N only matches an identical string.
            match n {
                None => x == y,
                Some(n) => x.encode_utf16().take(n).eq(y.encode_utf16().take(n)),
            }
        };
        let (left, right) = (
            self.compared_operand(name, a)?,
            self.compared_operand(name, b)?,
        );
        let single = |o: &Operand| match o {
            Operand::Text(s) => Some(s.clone()),
            _ => None,
        };
        let (shape, flags): ((usize, usize), Vec<bool>) = match (&left, &right) {
            (
                Operand::Cell { rows, cols, items },
                Operand::Cell {
                    rows: r2,
                    cols: c2,
                    items: i2,
                },
            ) => {
                if (rows, cols) == (r2, c2) {
                    (
                        (*rows, *cols),
                        items.iter().zip(i2).map(|(x, y)| same(x, y)).collect(),
                    )
                } else if items.len() == 1 {
                    ((*r2, *c2), i2.iter().map(|y| same(&items[0], y)).collect())
                } else if i2.len() == 1 {
                    (
                        (*rows, *cols),
                        items.iter().map(|x| same(x, &i2[0])).collect(),
                    )
                } else {
                    return Err(format!(
                        "{name}: cell array arguments must have the same size"
                    ));
                }
            }
            (Operand::Cell { rows, cols, items }, other)
            | (other, Operand::Cell { rows, cols, items }) => {
                let s = single(other);
                ((*rows, *cols), items.iter().map(|x| same(x, &s)).collect())
            }
            (l, r) => ((1, 1), vec![same(&single(l), &single(r))]),
        };
        if shape == (1, 1) {
            return Ok(Value::Logical(LogicalMatrix::scalar(flags[0])));
        }
        let data = flags.into_iter().map(u8::from).collect();
        Ok(Value::Logical(LogicalMatrix::from_column_vec(
            shape.0,
            shape.1,
            data,
            &self.cancel,
        )?))
    }

    fn find_positions(&self, s: &str, pattern: &str) -> Result<Matrix> {
        let mut positions = Vec::new();
        if !pattern.is_empty() {
            // Positions count UTF-16 units, as character arrays store them.
            let (mut byte, mut seen_bytes, mut seen_units) = (0usize, 0usize, 0usize);
            while let Some(found) = s[byte..].find(pattern) {
                if positions.len() % 1024 == 0 {
                    self.check_cancel()?;
                }
                // Long host responses can have more matches than fit in a
                // matrix. Cap growth before allocating the next buffer.
                if positions.len() >= MAX_CHARACTER_UNITS && positions.len() == positions.capacity()
                {
                    Matrix::checked_len(1, positions.len() + 1)?;
                    let next = (positions.len() * 2).min(crate::matrix::MAX_ELEMENTS);
                    self.preflight_elements(next)?;
                    positions
                        .try_reserve_exact(next - positions.len())
                        .map_err(|_| "strfind: cannot allocate match positions")?;
                }
                let at = byte + found;
                seen_units += s[seen_bytes..at].encode_utf16().count();
                seen_bytes = at;
                positions.push((seen_units + 1) as f64);
                byte = at + s[at..].chars().next().map_or(1, char::len_utf8);
            }
        }
        if positions.is_empty() {
            return Matrix::filled(0, 0, 0.);
        }
        Matrix::from_column_vec(1, positions.len(), positions)
    }

    fn strfind_call(&self, args: &[Value]) -> Result<Value> {
        let [subject, Value::Text(pattern)] = args else {
            return Err("strfind requires a string or cell array and a pattern string".into());
        };
        match subject {
            Value::Text(s) => Ok(Value::Matrix(self.find_positions(s, pattern)?)),
            Value::Container(Array::Cell(cell)) => {
                let items = self.cell_strings("strfind", cell)?;
                let mut found = Vec::with_capacity(items.len());
                for item in items {
                    let Some(s) = item else {
                        return Err("strfind: cell elements must be strings".into());
                    };
                    found.push(Array::Numeric(self.find_positions(&s, pattern)?));
                }
                self.cell_value(cell.rows(), cell.cols(), found)
            }
            _ => Err("strfind: first argument must be a string or cell array of strings".into()),
        }
    }

    fn num2cell_call(&self, args: &[Value]) -> Result<Value> {
        let value = match args {
            [value] => value,
            // Dense dimension grouping; sparse sources are dispatched earlier.
            [value, dim] => return dense_num2cell(self, value, dim),
            _ => return Err("num2cell: expected one or two inputs".into()),
        };
        // One input never folds an N-D source into a 2-D grid of scalars.
        if value.is_nd() {
            return Err(super::nd::unsupported("num2cell", args));
        }
        let (rows, cols) = match value {
            Value::Matrix(m) => (m.rows(), m.cols()),
            Value::Logical(m) => (m.rows(), m.cols()),
            Value::Complex(m) => (m.rows(), m.cols()),
            Value::Container(Array::Typed(m)) => (m.rows(), m.cols()),
            _ => return Err("num2cell: only numeric and logical inputs are supported yet".into()),
        };
        let len = rows * cols;
        if len > crate::script_containers::MAX_CELL_SLOTS {
            return Err("num2cell: result exceeds 65536 cells".into());
        }
        let mut items = Vec::with_capacity(len);
        for k in 0..len {
            if k % 1024 == 0 {
                self.check_cancel()?;
            }
            items.push(match value {
                Value::Matrix(m) => Array::Numeric(Matrix::scalar(m.data()[k])),
                Value::Logical(m) => Array::Logical(LogicalMatrix::scalar(m.data()[k] != 0)),
                Value::Complex(m) => {
                    Array::Complex(crate::ComplexMatrix::scalar(m.data()[k], &self.cancel)?)
                }
                Value::Container(Array::Typed(m)) => Array::Typed(m.select(1, 1, &[k])?),
                _ => unreachable!("checked above"),
            });
        }
        self.cell_value(rows, cols, items)
    }
}

const SPLIT_CACHE_LEN: usize = 64;
const SPLIT_CACHE_MAX_UNITS: usize = 64;

fn strsplit_hash_u16(slice: &[u16]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &u in slice {
        h ^= u64::from(u);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn strsplit_hash_ascii(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn strsplit_validate_utf16(engine: &Engine, units: &[u16]) -> Result<()> {
    let mut i = 0;
    while i < units.len() {
        engine.check_cancel()?;
        let end = (i + 4096).min(units.len());
        let Some(rel) = units[i..end].iter().position(|&u| (u & 0xF800) == 0xD800) else {
            i = end;
            continue;
        };
        i += rel;
        let u = units[i];
        if u <= 0xDBFF
            && units
                .get(i + 1)
                .is_some_and(|&lo| (0xDC00..=0xDFFF).contains(&lo))
        {
            i += 2;
            continue;
        }
        return Err("Character row contains an unpaired UTF-16 surrogate".into());
    }
    Ok(())
}

fn strsplit_chars_call(engine: &Engine, chars: &CharacterRow, rest_raw: &[Value]) -> Result<Value> {
    strsplit_validate_utf16(engine, chars.units())?;
    let converted;
    let rest: &[Value] = if rest_raw.iter().any(|v| {
        matches!(
            v,
            Value::QuotedString(_) | Value::Container(Array::Character(_))
        )
    }) {
        converted = engine.text_arguments(rest_raw.to_vec())?;
        &converted
    } else {
        rest_raw
    };
    let (delimiters, collapse) = strsplit_options(engine, rest)?;
    strsplit_u16(engine, chars.units(), &delimiters, collapse)
}

fn strsplit_options(engine: &Engine, rest: &[Value]) -> Result<(Vec<String>, bool)> {
    let mut rest = rest;
    let mut delimiters: Option<Vec<String>> = None;
    if let Some(first) = rest.first() {
        let is_option = matches!(first, Value::Text(t) if t.eq_ignore_ascii_case("collapsedelimiters"))
            && rest.len() == 2;
        if !is_option {
            let list = match first {
                Value::Text(d) => vec![tf::unescape(d)],
                Value::Container(Array::Cell(c)) => {
                    let mut list = Vec::with_capacity(c.len());
                    for item in engine.cell_strings("strsplit", c)? {
                        let Some(d) = item else {
                            return Err("strsplit: delimiters must be strings".into());
                        };
                        list.push(tf::unescape(&d));
                    }
                    list
                }
                _ => {
                    return Err(
                        "strsplit: delimiter must be a string or cell array of strings".into(),
                    );
                }
            };
            delimiters = Some(list);
            rest = &rest[1..];
        }
    }
    let mut collapse = true;
    match rest {
        [] => {}
        [Value::Text(name), value] if name.eq_ignore_ascii_case("collapsedelimiters") => {
            collapse = match value {
                Value::Logical(m) if m.len() == 1 => m.data()[0] != 0,
                Value::Matrix(m) if m.len() == 1 => m.data()[0] != 0.,
                _ => return Err("strsplit: CollapseDelimiters must be true or false".into()),
            };
        }
        [Value::Text(name), _] if name.eq_ignore_ascii_case("delimitertype") => {
            return Err("strsplit: DelimiterType is not supported yet".into());
        }
        _ => return Err("strsplit: unsupported option".into()),
    }
    let mut delimiters = delimiters.unwrap_or_else(|| {
        // MATLAB's default: {' ','\f','\n','\r','\t','\v'}, collapsed.
        [" ", "\u{c}", "\n", "\r", "\t", "\u{b}"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    });
    delimiters.retain(|d| !d.is_empty());
    if delimiters.is_empty() {
        return Err("strsplit: delimiters must not be empty".into());
    }
    if delimiters.len() > 1 {
        delimiters.sort_by_key(|d| std::cmp::Reverse(d.chars().count()));
    }
    Ok((delimiters, collapse))
}

struct SplitSlots<'a> {
    slots: Vec<Arc<Array>>,
    empty: Option<Arc<Array>>,
    use_cache: bool,
    cache: [Option<(u64, Arc<Array>)>; SPLIT_CACHE_LEN],
    engine: &'a Engine,
}

impl<'a> SplitSlots<'a> {
    fn new(engine: &'a Engine, use_cache: bool) -> Self {
        Self {
            slots: Vec::new(),
            empty: None,
            use_cache,
            cache: [const { None }; SPLIT_CACHE_LEN],
            engine,
        }
    }

    fn push_slot(&mut self, item: Arc<Array>) -> Result<()> {
        if self.slots.len() >= MAX_PIECES {
            return Err("strsplit: result exceeds 65536 cells".into());
        }
        if self.slots.len() == self.slots.capacity() {
            // Keep capacity within MAX_PIECES (CellArray::from_shared enforces this bound).
            let next = (self.slots.capacity().max(8) * 2).min(MAX_PIECES);
            self.slots.reserve_exact(next - self.slots.len());
        }
        self.slots.push(item);
        Ok(())
    }

    fn push_empty(&mut self) -> Result<()> {
        let item = match &self.empty {
            Some(empty) => empty.clone(),
            None => {
                let empty = Arc::new(Array::Character(CharacterRow::from_units(
                    Vec::new(),
                    &self.engine.cancel,
                )?));
                self.empty = Some(empty.clone());
                empty
            }
        };
        self.push_slot(item)
    }

    fn push_u16(&mut self, piece: &[u16]) -> Result<()> {
        if self.slots.len() >= MAX_PIECES {
            return Err("strsplit: result exceeds 65536 cells".into());
        }
        if self.slots.len().is_multiple_of(1024) {
            self.engine.check_cancel()?;
        }
        if piece.is_empty() {
            return self.push_empty();
        }
        if self.use_cache && piece.len() <= SPLIT_CACHE_MAX_UNITS {
            let h = strsplit_hash_u16(piece);
            let idx = (h as usize) & (SPLIT_CACHE_LEN - 1);
            if let Some((cached_h, cached)) = &self.cache[idx]
                && *cached_h == h
                && let Array::Character(ch) = cached.as_ref()
                && ch.units() == piece
            {
                return self.push_slot(cached.clone());
            }
            let item = Arc::new(Array::Character(CharacterRow::from_units(
                piece.to_vec(),
                &self.engine.cancel,
            )?));
            self.cache[idx] = Some((h, item.clone()));
            return self.push_slot(item);
        }
        let item = Arc::new(Array::Character(CharacterRow::from_units(
            piece.to_vec(),
            &self.engine.cancel,
        )?));
        self.push_slot(item)
    }

    fn push_str(&mut self, piece: &str) -> Result<()> {
        if self.slots.len() >= MAX_PIECES {
            return Err("strsplit: result exceeds 65536 cells".into());
        }
        if self.slots.len().is_multiple_of(1024) {
            self.engine.check_cancel()?;
        }
        if piece.is_empty() {
            return self.push_empty();
        }
        if piece.is_ascii() && piece.len() <= MAX_CHARACTER_UNITS {
            let bytes = piece.as_bytes();
            if self.use_cache && bytes.len() <= SPLIT_CACHE_MAX_UNITS {
                let h = strsplit_hash_ascii(bytes);
                let idx = (h as usize) & (SPLIT_CACHE_LEN - 1);
                if let Some((cached_h, cached)) = &self.cache[idx]
                    && *cached_h == h
                    && let Array::Character(ch) = cached.as_ref()
                    && ch.units().len() == bytes.len()
                    && ch
                        .units()
                        .iter()
                        .zip(bytes)
                        .all(|(&u, &b)| u == u16::from(b))
                {
                    return self.push_slot(cached.clone());
                }
                let mut units = Vec::with_capacity(bytes.len());
                units.extend(bytes.iter().map(|&b| u16::from(b)));
                let item = Arc::new(Array::Character(CharacterRow::from_units(
                    units,
                    &self.engine.cancel,
                )?));
                self.cache[idx] = Some((h, item.clone()));
                return self.push_slot(item);
            }
            let mut units = Vec::with_capacity(bytes.len());
            units.extend(bytes.iter().map(|&b| u16::from(b)));
            let item = Arc::new(Array::Character(CharacterRow::from_units(
                units,
                &self.engine.cancel,
            )?));
            return self.push_slot(item);
        }
        let item = Arc::new(Array::Character(CharacterRow::from_text(
            piece,
            &self.engine.cancel,
        )?));
        self.push_slot(item)
    }

    fn finish(self) -> Result<Value> {
        let cols = self.slots.len();
        Ok(CellArray::from_shared(1, cols, self.slots, &self.engine.cancel)?.into_array_value())
    }
}

fn strsplit_u16(
    engine: &Engine,
    units: &[u16],
    delimiters: &[String],
    collapse: bool,
) -> Result<Value> {
    let delims_u16: Vec<Vec<u16>> = delimiters
        .iter()
        .map(|d| d.encode_utf16().collect())
        .collect();
    let mut slots = SplitSlots::new(engine, units.len() >= 64);
    if delims_u16.len() == 1 && delims_u16[0].len() == 1 {
        let delim = delims_u16[0][0];
        let mut pos = 0;
        while pos < units.len() {
            let mut scan = pos;
            let found = loop {
                let end = (scan + 4096).min(units.len());
                if let Some(rel) = units[scan..end].iter().position(|&u| u == delim) {
                    break Some(scan + rel);
                }
                scan = end;
                if scan >= units.len() {
                    break None;
                }
                engine.check_cancel()?;
            };
            let Some(at) = found else {
                break;
            };
            slots.push_u16(&units[pos..at])?;
            pos = at + 1;
            if collapse {
                while pos < units.len() && units[pos] == delim {
                    pos += 1;
                    if pos.is_multiple_of(4096) {
                        engine.check_cancel()?;
                    }
                }
            }
        }
        slots.push_u16(&units[pos..])?;
    } else if delims_u16.iter().all(|d| d.len() == 1 && d[0] < 128) {
        let mut mask = 0u128;
        for d in &delims_u16 {
            mask |= 1u128 << d[0];
        }
        let is_delim = |u: u16| u < 128 && (mask & (1u128 << u)) != 0;
        let mut pos = 0;
        while pos < units.len() {
            let mut scan = pos;
            let found = loop {
                let end = (scan + 4096).min(units.len());
                if let Some(rel) = units[scan..end].iter().position(|&u| is_delim(u)) {
                    break Some(scan + rel);
                }
                scan = end;
                if scan >= units.len() {
                    break None;
                }
                engine.check_cancel()?;
            };
            let Some(at) = found else {
                break;
            };
            slots.push_u16(&units[pos..at])?;
            pos = at + 1;
            if collapse {
                while pos < units.len() && is_delim(units[pos]) {
                    pos += 1;
                    if pos.is_multiple_of(4096) {
                        engine.check_cancel()?;
                    }
                }
            }
        }
        slots.push_u16(&units[pos..])?;
    } else {
        let mut start = 0;
        let mut i = 0;
        let mut steps = 0usize;
        while i < units.len() {
            if steps.is_multiple_of(4096) {
                engine.check_cancel()?;
            }
            steps += 1;
            if let Some(len) = delims_u16
                .iter()
                .find(|d| units[i..].starts_with(d))
                .map(Vec::len)
            {
                slots.push_u16(&units[start..i])?;
                i += len;
                if collapse {
                    while i < units.len() {
                        if steps.is_multiple_of(4096) {
                            engine.check_cancel()?;
                        }
                        steps += 1;
                        match delims_u16
                            .iter()
                            .find(|d| units[i..].starts_with(d))
                            .map(Vec::len)
                        {
                            Some(len) => i += len,
                            None => break,
                        }
                    }
                }
                start = i;
            } else {
                i += 1;
            }
        }
        slots.push_u16(&units[start..])?;
    }
    slots.finish()
}

fn strsplit_str(engine: &Engine, s: &str, delimiters: &[String], collapse: bool) -> Result<Value> {
    let bytes = s.as_bytes();
    let mut slots = SplitSlots::new(engine, bytes.len() >= 64);
    if delimiters.len() == 1 && delimiters[0].len() == 1 && delimiters[0].as_bytes()[0] < 128 {
        let delim = delimiters[0].as_bytes()[0];
        let mut pos = 0;
        while pos < bytes.len() {
            let mut scan = pos;
            let found = loop {
                let end = (scan + 4096).min(bytes.len());
                if let Some(rel) = bytes[scan..end].iter().position(|&b| b == delim) {
                    break Some(scan + rel);
                }
                scan = end;
                if scan >= bytes.len() {
                    break None;
                }
                engine.check_cancel()?;
            };
            let Some(at) = found else {
                break;
            };
            slots.push_str(&s[pos..at])?;
            pos = at + 1;
            if collapse {
                while pos < bytes.len() && bytes[pos] == delim {
                    pos += 1;
                    if pos.is_multiple_of(4096) {
                        engine.check_cancel()?;
                    }
                }
            }
        }
        slots.push_str(&s[pos..])?;
    } else if delimiters
        .iter()
        .all(|d| d.len() == 1 && d.as_bytes()[0] < 128)
    {
        let mut mask = 0u128;
        for d in delimiters {
            mask |= 1u128 << d.as_bytes()[0];
        }
        let is_delim = |b: u8| b < 128 && (mask & (1u128 << b)) != 0;
        let mut pos = 0;
        while pos < bytes.len() {
            let mut scan = pos;
            let found = loop {
                let end = (scan + 4096).min(bytes.len());
                if let Some(rel) = bytes[scan..end].iter().position(|&b| is_delim(b)) {
                    break Some(scan + rel);
                }
                scan = end;
                if scan >= bytes.len() {
                    break None;
                }
                engine.check_cancel()?;
            };
            let Some(at) = found else {
                break;
            };
            slots.push_str(&s[pos..at])?;
            pos = at + 1;
            if collapse {
                while pos < bytes.len() && is_delim(bytes[pos]) {
                    pos += 1;
                    if pos.is_multiple_of(4096) {
                        engine.check_cancel()?;
                    }
                }
            }
        }
        slots.push_str(&s[pos..])?;
    } else {
        let mut start = 0;
        let mut i = 0;
        let mut steps = 0usize;
        while i < s.len() {
            if steps.is_multiple_of(4096) {
                engine.check_cancel()?;
            }
            steps += 1;
            if let Some(len) = delimiters
                .iter()
                .find(|d| s[i..].starts_with(d.as_str()))
                .map(String::len)
            {
                slots.push_str(&s[start..i])?;
                i += len;
                if collapse {
                    while i < s.len() {
                        if steps.is_multiple_of(4096) {
                            engine.check_cancel()?;
                        }
                        steps += 1;
                        match delimiters
                            .iter()
                            .find(|d| s[i..].starts_with(d.as_str()))
                            .map(String::len)
                        {
                            Some(len) => i += len,
                            None => break,
                        }
                    }
                }
                start = i;
            } else {
                i += s[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
        slots.push_str(&s[start..])?;
    }
    slots.finish()
}
