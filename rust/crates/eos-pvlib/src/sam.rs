//! The module and inverter databases of SAM as pvlib reads them:
//! `pvlib/pvsystem.py:retrieve_sam`, `_parse_raw_sam_df` and
//! `_normalize_sam_product_names`, with the part of `pandas.read_csv` they rely on
//! (`readcsv`).
//!
//! pvlib returns a data frame with one column per product and one row per parameter. The
//! values of a column have one dtype ([`Dtype`]): pandas infers a type for each parameter
//! of a file, the transpose finds one for all of them, and a database merged from several
//! files holds the dtype of the file a product came from. [`SamValue`] keeps the Python
//! type of each value.

use std::collections::{HashMap, HashSet};

mod readcsv;

use readcsv::{Column, Index};

use crate::pystr::{self, FloatError};

/// One value of a database.
#[derive(Debug, Clone, PartialEq)]
pub enum SamValue {
    /// An int: a numpy int in a product of dtype int64, a Python int in one of dtype
    /// object.
    Int(i64),
    /// A float. A value that is missing in the file is NaN, also for a parameter that
    /// holds text.
    Float(f64),
    /// A bool: a numpy bool in a product of dtype bool, a Python bool in one of dtype
    /// object.
    Bool(bool),
    /// Text.
    Str(Box<str>),
}

impl SamValue {
    /// Returns the value as a float where Python computes with it: ints, floats, and
    /// bools, which are 0 and 1 in Python arithmetic.
    #[must_use]
    pub fn number(&self) -> Option<f64> {
        match self {
            #[expect(clippy::cast_precision_loss, reason = "parameters are far below 2^53")]
            Self::Int(value) => Some(*value as f64),
            Self::Float(value) => Some(*value),
            Self::Bool(flag) => Some(f64::from(u8::from(*flag))),
            Self::Str(_) => None,
        }
    }
}

/// What makes a file unreadable as a SAM database.
///
/// `Display` is the message of the exception pandas or pvlib raises, except for
/// [`SamError::Unsupported`]: a file the port does not read (see [`Unsupported`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SamError {
    /// The file has no header line (`pandas.errors.EmptyDataError`).
    Empty,
    /// A row after the first one has more fields than the row before it
    /// (`pandas.errors.ParserError`).
    TooManyFields {
        /// Number of the line, as the parser counts them: from 1, a line break inside
        /// quotes does not count.
        line: u64,
        /// Fields of the row before.
        expected: usize,
        /// Fields of the row.
        found: usize,
    },
    /// The first row has more than one field beyond the header: more columns without a
    /// name than the one index pvlib asks for (`pandas.errors.ParserError`).
    IndexColumns {
        /// Fields of the first row beyond the header.
        leading: usize,
    },
    /// The text ends inside a quoted field (`pandas.errors.ParserError`).
    EofInString {
        /// Lines ended before the field, as the parser counts them.
        row: u64,
    },
    /// The first column holds numbers or truth values instead of product names
    /// (`AttributeError` of the `.str` accessor in pvlib). The value is the kind of the
    /// column as pandas names it: `integer`, `floating` or `boolean`.
    NamesNotText(&'static str),
    /// The first column, which the header names, holds an int that `float()` rounds to an
    /// infinity (`OverflowError` of the second conversion of the index by pandas).
    NamesTooLargeForFloat,
    /// A value of the parameter `ADRCoefficients` is not text, so pvlib cannot strip it
    /// (`AttributeError`). The value is the name of its Python type.
    AdrNotText(&'static str),
    /// A word of a value of `ADRCoefficients` is not a number for `float()` (the
    /// `ValueError` of `float`).
    AdrNotNumber(FloatError),
    /// The lists of floats pvlib makes of `ADRCoefficients` do not go into a frame of
    /// dtype str (`TypeError`): where `ADRCoefficients` is one of several parameters, or
    /// the only one and the first list holds a number other than NaN.
    AdrInStrFrame,
    /// `ADRCoefficients` is the only parameter of a frame of dtype str and the first list
    /// of floats pvlib makes of it is empty or holds only NaN
    /// (`ValueError: assignment destination is read-only` of numpy).
    AdrReadOnly,
    /// The port does not read the file (see [`Unsupported`]).
    Unsupported(Unsupported),
}

/// The files and lookups the port does not support. Each is one that pandas and pvlib
/// read or answer, except where the variant says otherwise. The port refuses them so
/// that it gives no other table than pandas; the golden cases and random texts of the
/// tests find none, which is no proof for every text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsupported {
    /// A product has no name: pandas labels it NaN.
    NameMissing,
    /// A NUL character. pandas reads it as the end of a C string in some places; the port
    /// stops before it reads the file, also where pvlib would raise later.
    Nul,
    /// A column of ints beyond signed 64 bits (uint64 or Python ints) in a frame that is
    /// not float64: pandas keeps the ints, a frame of uint64 or object.
    BigIntegers {
        /// Position of the column in the file, from 0.
        column: usize,
    },
    /// A column whose type differs between two chunks of rows that pandas converts
    /// separately: pandas joins them as object (`DtypeWarning`). The port stops when it
    /// converts the column, also where pvlib would raise later.
    MixedChunks {
        /// Position of the column in the file, from 0.
        column: usize,
    },
    /// Two parameters with the same name after spaces became underscores: pandas has a
    /// row label that selects two rows.
    RepeatedParameter(String),
    /// The parameter `ADRCoefficients` of a frame of dtype object, whose values pvlib
    /// turns into lists of floats.
    AdrCoefficients,
    /// A product name the database holds more than once: `database[name]` is a frame.
    DuplicatedName(String),
}

impl SamError {
    /// Returns the name of the Python exception class, `None` where the reference
    /// raises none.
    #[must_use]
    pub fn kind(&self) -> Option<&'static str> {
        match self {
            Self::Empty => Some("EmptyDataError"),
            Self::TooManyFields { .. } | Self::IndexColumns { .. } | Self::EofInString { .. } => {
                Some("ParserError")
            }
            Self::NamesNotText(_) | Self::AdrNotText(_) => Some("AttributeError"),
            Self::AdrNotNumber(_) | Self::AdrReadOnly => Some("ValueError"),
            Self::AdrInStrFrame => Some("TypeError"),
            Self::NamesTooLargeForFloat => Some("OverflowError"),
            Self::Unsupported(_) => None,
        }
    }
}

impl std::fmt::Display for Unsupported {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NameMissing => formatter.write_str("a product has no name"),
            Self::Nul => formatter.write_str("the text holds a NUL character"),
            Self::BigIntegers { column } => {
                write!(
                    formatter,
                    "column {column} holds ints beyond signed 64 bits"
                )
            }
            Self::MixedChunks { column } => write!(
                formatter,
                "column {column} has different types in two chunks of rows"
            ),
            Self::RepeatedParameter(name) => write!(formatter, "the parameter {name} repeats"),
            Self::AdrCoefficients => formatter.write_str("the parameter ADRCoefficients"),
            Self::DuplicatedName(name) => {
                write!(formatter, "the name {name} selects several products")
            }
        }
    }
}

impl std::fmt::Display for SamError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("No columns to parse from file"),
            Self::TooManyFields {
                line,
                expected,
                found,
            } => writeln!(
                formatter,
                "Error tokenizing data. C error: Expected {expected} fields in line {line}, saw {found}"
            ),
            Self::IndexColumns { leading } => write!(
                formatter,
                "Could not construct index. Requested to use 1 number of columns, but \
                 {leading} left to parse."
            ),
            Self::EofInString { row } => write!(
                formatter,
                "Error tokenizing data. C error: EOF inside string starting at row {row}"
            ),
            Self::NamesNotText(kind) => write!(
                formatter,
                "Can only use .str accessor with string values, not {kind}"
            ),
            Self::NamesTooLargeForFloat => formatter.write_str("int too large to convert to float"),
            Self::AdrNotText(kind) => {
                write!(formatter, "'{kind}' object has no attribute 'strip'")
            }
            Self::AdrNotNumber(error) => error.fmt(formatter),
            Self::AdrInStrFrame => formatter.write_str(
                "Invalid value for dtype 'str'. Value should be a string or missing value \
                 (or array of those).",
            ),
            Self::AdrReadOnly => formatter.write_str("assignment destination is read-only"),
            Self::Unsupported(reason) => write!(
                formatter,
                "the SAM reader of eos-pvlib does not support this file: {reason}"
            ),
        }
    }
}

impl std::error::Error for SamError {}

/// The dtype of a product, a column of the data frame. After the transpose all products
/// of a file have the type pandas finds for all values of the file: int64 or float64 if
/// every column of the file is numeric (float64 if one is), bool if every one is bool,
/// str if every one is text, otherwise object, which keeps the Python type of each value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dtype {
    /// int64: the values are [`SamValue::Int`], numpy ints.
    Int64,
    /// float64: the values are [`SamValue::Float`].
    Float64,
    /// bool: the values are [`SamValue::Bool`], numpy bools.
    Bool,
    /// object: Python ints, floats, bools and strings.
    Object,
    /// str: strings and NaN.
    Str,
}

impl Dtype {
    /// Returns whether the values are numpy scalars rather than Python objects.
    #[must_use]
    pub fn is_numpy(self) -> bool {
        matches!(self, Self::Int64 | Self::Float64 | Self::Bool)
    }

    /// Returns the name pandas gives the dtype.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Int64 => "int64",
            Self::Float64 => "float64",
            Self::Bool => "bool",
            Self::Object => "object",
            Self::Str => "str",
        }
    }

    /// Returns the dtype of a name pandas gives it.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::Int64,
            Self::Float64,
            Self::Bool,
            Self::Object,
            Self::Str,
        ]
        .into_iter()
        .find(|dtype| dtype.name() == name)
    }

    /// Returns the dtype after `reindex` added missing values (NaN).
    fn with_missing(self) -> Self {
        match self {
            Self::Int64 => Self::Float64,
            Self::Bool => Self::Object,
            other => other,
        }
    }
}

/// Returns `pvlib/pvsystem.py:_normalize_sam_product_names` of one name: the characters
/// `` -.()[]:+/",`` become underscores, so that a name is a valid Python identifier.
#[must_use]
pub fn normalize_sam_product_name(name: &str) -> String {
    const BAD_CHARS: &str = " -.()[]:+/\",";
    name.chars()
        .map(|character| {
            if BAD_CHARS.contains(character) {
                '_'
            } else {
                character
            }
        })
        .collect()
}

/// A database of modules or inverters: the data frame of `retrieve_sam`.
#[derive(Debug, Clone, PartialEq)]
pub struct SamDatabase {
    /// The row labels: names of the parameters.
    parameters: Vec<String>,
    /// The column labels: normalized names of the products. A file can hold a name twice.
    names: Vec<String>,
    /// The dtype of each product.
    dtypes: Vec<Dtype>,
    /// The values of each product, one per parameter.
    values: Vec<Vec<SamValue>>,
    /// The first column of each name and the number of columns with it.
    first: HashMap<String, (usize, usize)>,
}

/// One product of a database: a column of the data frame, a pandas series in Python.
#[derive(Debug, Clone, Copy)]
pub struct SamModel<'a> {
    database: &'a SamDatabase,
    column: usize,
}

impl<'a> SamModel<'a> {
    /// Returns the normalized name of the product, the `name` of the series.
    #[must_use]
    pub fn name(&self) -> &'a str {
        &self.database.names[self.column]
    }

    /// Returns the dtype of the series.
    #[must_use]
    pub fn dtype(&self) -> Dtype {
        self.database.dtypes[self.column]
    }

    /// Returns the value of a parameter, `None` if the database has no such row.
    #[must_use]
    pub fn get(&self, parameter: &str) -> Option<&'a SamValue> {
        let row = self
            .database
            .parameters
            .iter()
            .position(|name| name == parameter)?;
        Some(&self.database.values[self.column][row])
    }

    /// Returns the value of a parameter as a float, NaN if it is missing or text.
    #[must_use]
    pub fn number(&self, parameter: &str) -> f64 {
        self.get(parameter)
            .and_then(SamValue::number)
            .unwrap_or(f64::NAN)
    }

    /// Returns the parameters with their values in the order of the rows.
    pub fn items(&self) -> impl Iterator<Item = (&'a str, &'a SamValue)> {
        self.database
            .parameters
            .iter()
            .map(String::as_str)
            .zip(&self.database.values[self.column])
    }
}

/// Returns the dtype of the transposed frame: the common type of the columns of a file
/// (`find_common_type`: int64, uint64 and float64 make float64, any other mix object), and
/// float64 for a file without columns besides the names.
///
/// A column of ints beyond signed 64 bits keeps its ints in any other frame than float64,
/// which the port does not hold: the second value is then [`Unsupported::BigIntegers`],
/// and the dtype is the one pvlib sees (object, or uint64 for a frame of uint64 only,
/// whose values are ints for pvlib too).
fn frame_dtype(columns: &[Column]) -> (Dtype, Option<Unsupported>) {
    let numeric =
        |column: &Column| matches!(column, Column::Int(_) | Column::UInt(_) | Column::Float(_));
    let kind = |column: &Column| match column {
        Column::Int(_) => Some(Dtype::Int64),
        Column::Float(_) => Some(Dtype::Float64),
        Column::Bool(_) => Some(Dtype::Bool),
        Column::BoolOrNan(_) | Column::PyInts(_) => Some(Dtype::Object),
        Column::Str(_) => Some(Dtype::Str),
        Column::UInt(_) => None,
    };
    let dtype = match columns.split_first() {
        None => Dtype::Float64,
        Some((first, rest))
            if !matches!(first, Column::UInt(_))
                && rest.iter().all(|column| kind(column) == kind(first)) =>
        {
            kind(first).unwrap_or(Dtype::Object)
        }
        _ if columns.iter().all(numeric)
            && !columns
                .iter()
                .all(|column| matches!(column, Column::UInt(_))) =>
        {
            Dtype::Float64
        }
        _ => Dtype::Object,
    };
    let big = columns
        .iter()
        .position(|column| matches!(column, Column::UInt(_) | Column::PyInts(_)))
        .filter(|_| dtype != Dtype::Float64)
        .map(|column| Unsupported::BigIntegers { column: column + 1 });
    (dtype, big)
}

/// Returns the value of row `row` of a column in a frame of dtype `dtype`, `None` for an
/// int beyond signed 64 bits that the frame keeps.
fn cell(column: &Column, row: usize, dtype: Dtype) -> Option<SamValue> {
    Some(match column {
        #[expect(
            clippy::cast_precision_loss,
            reason = "astype(float64) of the reference"
        )]
        Column::Int(values) if dtype == Dtype::Float64 => SamValue::Float(values[row] as f64),
        Column::Int(values) => SamValue::Int(values[row]),
        #[expect(
            clippy::cast_precision_loss,
            reason = "astype(float64) of the reference"
        )]
        Column::UInt(values) if dtype == Dtype::Float64 => SamValue::Float(values[row] as f64),
        Column::UInt(_) | Column::PyInts(_) => return None,
        Column::Float(values) => SamValue::Float(values[row]),
        Column::Bool(values) => SamValue::Bool(values[row]),
        Column::BoolOrNan(values) => values[row].map_or(SamValue::Float(f64::NAN), SamValue::Bool),
        Column::Str(values) => values[row]
            .as_deref()
            .map_or(SamValue::Float(f64::NAN), |text| SamValue::Str(text.into())),
    })
}

/// Returns row `row` of a column in a frame of dtype `dtype` as `Series.map` passes it
/// to a function (`astype(object)`): the text, or else the name of its Python type.
fn python_value(column: &Column, row: usize, dtype: Dtype) -> Result<&str, &'static str> {
    match column {
        Column::Int(_) | Column::UInt(_) if dtype == Dtype::Float64 => Err("float"),
        Column::Int(_) | Column::UInt(_) => Err("int"),
        Column::PyInts(values) => Err(if values[row].is_some() {
            "int"
        } else {
            "float"
        }),
        Column::Float(_) => Err("float"),
        Column::Bool(_) => Err("bool"),
        Column::BoolOrNan(values) => Err(if values[row].is_some() {
            "bool"
        } else {
            "float"
        }),
        Column::Str(values) => values[row].as_deref().ok_or("float"),
    }
}

/// Returns `text.strip(' []').split()` of Python: the words between Unicode white space
/// (`str.isspace()`) after spaces and brackets at both ends are removed.
fn adr_words(text: &str) -> impl Iterator<Item = &str> {
    text.trim_matches([' ', '[', ']'])
        .split(pystr::is_python_space)
        .filter(|word| !word.is_empty())
}

/// Returns what `pvlib/pvsystem.py:_parse_raw_sam_df` does with the parameter
/// `ADRCoefficients`, the column `column` of a file of `parameters` parameters whose frame
/// has dtype `dtype`:
///
/// ```python
/// df.loc[ad_ce] = df.loc[ad_ce].map(lambda x: list(
///     map(float, x.strip(' []').split())))
/// ```
///
/// `Ok(true)` if pvlib stores lists of floats in the frame (object), `Ok(false)` if there
/// is no product.
///
/// # Errors
///
/// The exceptions pvlib raises: [`SamError::AdrNotText`] and [`SamError::AdrNotNumber`] of
/// the first product they occur for, once every word is read; then
/// [`SamError::AdrReadOnly`] and [`SamError::AdrInStrFrame`] for the lists of a frame of
/// dtype str.
fn adr_coefficients(
    column: &Column,
    products: usize,
    parameters: usize,
    dtype: Dtype,
) -> Result<bool, SamError> {
    let mut first_missing = false;
    for row in 0..products {
        let text = python_value(column, row, dtype).map_err(SamError::AdrNotText)?;
        let mut only_nan = true;
        for word in adr_words(text) {
            only_nan &= pystr::float(word).map_err(SamError::AdrNotNumber)?.is_nan();
        }
        if row == 0 {
            first_missing = only_nan;
        }
    }
    match dtype {
        _ if products == 0 => Ok(false),
        // With one parameter, pandas 3.1.2 sets the row through `Block.setitem`: where the
        // first list is empty or holds only NaN, the check of the StringArray passes and
        // the write into its numpy array raises the ValueError; any other first list
        // fails the check (TypeError). With several parameters it sets the row through
        // `self.values[:] = values`, whose check fails for every list (TypeError).
        Dtype::Str if parameters == 1 && first_missing => Err(SamError::AdrReadOnly),
        Dtype::Str => Err(SamError::AdrInStrFrame),
        _ => Ok(true),
    }
}

/// Why `pd.Series(values, dtype=dtype)` does not hold the values of a product, as
/// [`SamDatabase::from_models`] checks them. `Display` is the message of the exception
/// of pandas, except for the variants that the port refuses on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeriesError {
    /// A NaN for int64 (`ValueError`).
    NanToInteger,
    /// A float that is not whole for int64 (`ValueError`).
    NotIntegral,
    /// A float outside of int64, or infinite (`OverflowError`).
    Overflow,
    /// Text for int64 or float64, which pandas converts with numpy's parser of numbers;
    /// the port does not.
    TextToNumber(Dtype),
    /// A product does not have one value per parameter; pandas aligns series by label,
    /// the port takes the values in the order of the parameters.
    Length {
        /// The name of the product.
        name: String,
        /// The number of its values.
        values: usize,
        /// The number of parameters.
        parameters: usize,
    },
}

impl SeriesError {
    /// Returns the name of the Python exception class, `None` where the port refuses on
    /// its own.
    #[must_use]
    pub fn kind(&self) -> Option<&'static str> {
        match self {
            Self::NanToInteger | Self::NotIntegral => Some("ValueError"),
            Self::Overflow => Some("OverflowError"),
            Self::TextToNumber(_) | Self::Length { .. } => None,
        }
    }
}

impl std::fmt::Display for SeriesError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NanToInteger => formatter.write_str("cannot convert float NaN to integer"),
            Self::NotIntegral => formatter.write_str("Trying to coerce float values to integers"),
            Self::Overflow => formatter.write_str(
                "The elements provided in the data cannot all be casted to the dtype int64",
            ),
            Self::TextToNumber(dtype) => write!(
                formatter,
                "eos-pvlib does not convert text to {}",
                dtype.name()
            ),
            Self::Length {
                name,
                values,
                parameters,
            } => write!(
                formatter,
                "the product {name} has {values} values for {parameters} parameters"
            ),
        }
    }
}

impl std::error::Error for SeriesError {}

/// Returns the values of a product as `pd.Series(values, dtype=dtype)` holds them.
///
/// # Errors
///
/// See [`SeriesError`]: for int64 the error of the first NaN or float outside of int64,
/// else the one of a float that is not whole, as pandas checks them.
fn series_values(values: Vec<SamValue>, dtype: Dtype) -> Result<Vec<SamValue>, SeriesError> {
    let int = |flag: bool| i64::from(flag);
    match dtype {
        Dtype::Object => Ok(values),
        Dtype::Float64 => values
            .into_iter()
            .map(|value| match value {
                #[expect(clippy::cast_precision_loss, reason = "astype(float64)")]
                SamValue::Int(value) => Ok(SamValue::Float(value as f64)),
                SamValue::Bool(flag) => Ok(SamValue::Float(f64::from(u8::from(flag)))),
                SamValue::Float(value) => Ok(SamValue::Float(value)),
                SamValue::Str(_) => Err(SeriesError::TextToNumber(dtype)),
            })
            .collect(),
        Dtype::Int64 => {
            // pandas checks NaN and the range in the order of the values, whole numbers
            // after both.
            let mut not_integral = false;
            let mut ints = Vec::with_capacity(values.len());
            for value in values {
                ints.push(match value {
                    SamValue::Int(value) => SamValue::Int(value),
                    SamValue::Bool(flag) => SamValue::Int(int(flag)),
                    SamValue::Float(value) if value.is_nan() => {
                        return Err(SeriesError::NanToInteger);
                    }
                    // -2**63 is the smallest int64, 2**63 the first float beyond.
                    SamValue::Float(value)
                        if !(-9.223_372_036_854_776e18..9.223_372_036_854_776e18)
                            .contains(&value) =>
                    {
                        return Err(SeriesError::Overflow);
                    }
                    SamValue::Float(value) => {
                        not_integral |= value.fract() != 0.0;
                        #[expect(
                            clippy::cast_possible_truncation,
                            reason = "a float in the range of int64"
                        )]
                        SamValue::Int(value as i64)
                    }
                    SamValue::Str(_) => return Err(SeriesError::TextToNumber(dtype)),
                });
            }
            if not_integral {
                return Err(SeriesError::NotIntegral);
            }
            Ok(ints)
        }
        // astype(bool): the truth value of each Python object.
        Dtype::Bool => Ok(values
            .into_iter()
            .map(|value| {
                SamValue::Bool(match value {
                    SamValue::Int(value) => value != 0,
                    SamValue::Float(value) => value != 0.0,
                    SamValue::Bool(flag) => flag,
                    SamValue::Str(text) => !text.is_empty(),
                })
            })
            .collect()),
        Dtype::Str => values
            .into_iter()
            .map(|value| match value {
                SamValue::Int(value) => Ok(SamValue::Str(value.to_string().into())),
                SamValue::Bool(flag) => {
                    Ok(SamValue::Str(if flag { "True" } else { "False" }.into()))
                }
                SamValue::Float(value) if value.is_nan() => Ok(SamValue::Float(value)),
                SamValue::Float(value) => Ok(SamValue::Str(pystr::float_repr(value).into())),
                SamValue::Str(text) => Ok(SamValue::Str(text)),
            })
            .collect(),
    }
}

impl SamDatabase {
    /// Builds a database from its parts.
    fn new(
        parameters: Vec<String>,
        names: Vec<String>,
        dtypes: Vec<Dtype>,
        values: Vec<Vec<SamValue>>,
    ) -> Self {
        let mut first: HashMap<String, (usize, usize)> = HashMap::with_capacity(names.len());
        for (column, name) in names.iter().enumerate() {
            first.entry(name.clone()).or_insert((column, 0)).1 += 1;
        }
        Self {
            parameters,
            names,
            dtypes,
            values,
            first,
        }
    }

    /// Returns a database of products given as name and values, one value per parameter,
    /// all of one dtype: `pd.DataFrame` of series `pd.Series(values, dtype=dtype)`.
    ///
    /// The values are converted to the dtype as pandas converts them: ints and bools to
    /// floats for float64, bools and whole floats to ints for int64, any value to its truth
    /// for bool, ints, bools and floats to their `str()` for str (NaN stays).
    ///
    /// # Errors
    ///
    /// See [`SeriesError`].
    pub fn from_models(
        parameters: Vec<String>,
        models: Vec<(String, Vec<SamValue>)>,
        dtype: Dtype,
    ) -> Result<Self, SeriesError> {
        let dtypes = vec![dtype; models.len()];
        let mut names = Vec::with_capacity(models.len());
        let mut values = Vec::with_capacity(models.len());
        for (name, product) in models {
            if product.len() != parameters.len() {
                return Err(SeriesError::Length {
                    name,
                    values: product.len(),
                    parameters: parameters.len(),
                });
            }
            values.push(series_values(product, dtype)?);
            names.push(name);
        }
        Ok(Self::new(parameters, names, dtypes, values))
    }

    /// Returns `pvlib/pvsystem.py:_parse_raw_sam_df` of the text of a SAM library file:
    /// `pandas.read_csv(file, index_col=0, skiprows=[1, 2])`, spaces in the parameter
    /// names replaced by underscores, the product names normalized, transposed.
    ///
    /// `read_csv` is the C parser of pandas with the options pvlib passes (see the module
    /// `readcsv`). pvlib then turns the values of a parameter `ADRCoefficients` into lists
    /// of floats. A table that the port does not hold is refused with
    /// [`SamError::Unsupported`]. The exceptions of pandas and pvlib come before these
    /// refusals, except for [`Unsupported::Nul`] and [`Unsupported::MixedChunks`], which
    /// stop the port while it reads the file, also where pandas or pvlib raise later. The
    /// golden cases and random texts of the tests find no text that gives another table
    /// than pandas.
    ///
    /// # Errors
    ///
    /// See [`SamError`].
    pub fn parse(csv: &str) -> Result<Self, SamError> {
        let table = readcsv::read_csv(csv)?;
        let names = match table.index {
            Index::Names(names) => names,
            Index::NotText(kind) => return Err(SamError::NamesNotText(kind)),
            Index::IntTooLargeForFloat => return Err(SamError::NamesTooLargeForFloat),
        };
        let parameters: Vec<String> = table
            .columns
            .iter()
            .map(|name| name.replace(' ', "_"))
            .collect();
        let (dtype, big) = frame_dtype(&table.data);
        let adr_lists = match parameters.iter().position(|name| name == "ADRCoefficients") {
            Some(row) => adr_coefficients(&table.data[row], names.len(), parameters.len(), dtype)?,
            None => false,
        };
        let names = names
            .into_iter()
            .map(|name| {
                name.as_deref()
                    .map(normalize_sam_product_name)
                    .ok_or(SamError::Unsupported(Unsupported::NameMissing))
            })
            .collect::<Result<Vec<String>, SamError>>()?;
        let mut seen = HashSet::with_capacity(parameters.len());
        if let Some(repeated) = parameters.iter().find(|name| !seen.insert(name.as_str())) {
            return Err(SamError::Unsupported(Unsupported::RepeatedParameter(
                repeated.clone(),
            )));
        }
        if let Some(big) = big {
            return Err(SamError::Unsupported(big));
        }
        if adr_lists {
            return Err(SamError::Unsupported(Unsupported::AdrCoefficients));
        }
        let unsupported =
            |column: usize| SamError::Unsupported(Unsupported::BigIntegers { column: column + 1 });
        let values = (0..names.len())
            .map(|row| {
                table
                    .data
                    .iter()
                    .enumerate()
                    .map(|(column, values)| {
                        cell(values, row, dtype).ok_or_else(|| unsupported(column))
                    })
                    .collect::<Result<Vec<SamValue>, SamError>>()
            })
            .collect::<Result<Vec<Vec<SamValue>>, SamError>>()?;
        let dtypes = vec![dtype; names.len()];
        Ok(Self::new(parameters, names, dtypes, values))
    }

    /// Returns the names of the parameters, the index of the data frame.
    #[must_use]
    pub fn parameters(&self) -> &[String] {
        &self.parameters
    }

    /// Returns the names of the products, the columns of the data frame.
    #[must_use]
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Returns the number of products.
    #[must_use]
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// Returns whether the database holds no product.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Returns whether a product of that name exists: `name in database`.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.first.contains_key(name)
    }

    /// Returns the product of a name: `database[name]`, `None` if there is none.
    ///
    /// # Errors
    ///
    /// [`Unsupported::DuplicatedName`] for a name of several products, for which pandas
    /// returns a frame.
    pub fn get(&self, name: &str) -> Result<Option<SamModel<'_>>, SamError> {
        match self.first.get(name) {
            None => Ok(None),
            Some(&(_, count)) if count > 1 => Err(SamError::Unsupported(
                Unsupported::DuplicatedName(name.to_owned()),
            )),
            Some(&(column, _)) => Ok(Some(SamModel {
                database: self,
                column,
            })),
        }
    }

    /// Returns the products in the order of the columns: `database.items()`.
    pub fn models(&self) -> impl Iterator<Item = SamModel<'_>> {
        (0..self.names.len()).map(|column| SamModel {
            database: self,
            column,
        })
    }

    /// Returns `database.loc[:, ~database.columns.duplicated()]`: of products with the same
    /// name only the first one.
    #[must_use]
    pub fn without_duplicated_names(&self) -> Self {
        let mut seen = HashSet::with_capacity(self.names.len());
        let mut names = Vec::new();
        let mut dtypes = Vec::new();
        let mut values = Vec::new();
        for ((name, dtype), product) in self.names.iter().zip(&self.dtypes).zip(&self.values) {
            if seen.insert(name.as_str()) {
                names.push(name.clone());
                dtypes.push(*dtype);
                values.push(product.clone());
            }
        }
        Self::new(self.parameters.clone(), names, dtypes, values)
    }

    /// Returns the step of the EMHASS procedure that
    /// `prediction/pvforecastpvlib.py:_update_cec_database` repeats: this database with
    /// the products of `other` whose names it does not hold yet, and their number.
    ///
    /// ```python
    /// cols_to_keep = [col for col in other.columns if col not in database.columns]
    /// database = pd.concat([database, other[cols_to_keep]], axis=1)
    /// ```
    ///
    /// The rows are the parameters of both in the order of their first appearance; a
    /// product has NaN for a parameter its file does not hold, and then the dtype that can
    /// hold NaN (int64 becomes float64, bool becomes object).
    #[must_use]
    pub fn with_missing_from(&self, other: &Self) -> (Self, usize) {
        let cols_to_keep: Vec<&String> = other
            .names
            .iter()
            .filter(|name| !self.contains(name))
            .collect();

        let mut parameters = self.parameters.clone();
        for parameter in &other.parameters {
            if !parameters.contains(parameter) {
                parameters.push(parameter.clone());
            }
        }
        let reindex = |database: &Self, column: usize| -> (Dtype, Vec<SamValue>) {
            let mut dtype = database.dtypes[column];
            let missing = parameters.len() > database.parameters.len();
            if missing {
                dtype = dtype.with_missing();
            }
            let values = parameters
                .iter()
                .map(|parameter| {
                    match database
                        .parameters
                        .iter()
                        .position(|name| name == parameter)
                    {
                        Some(row) => match &database.values[column][row] {
                            #[expect(clippy::cast_precision_loss, reason = "astype(float64)")]
                            SamValue::Int(int) if dtype == Dtype::Float64 => {
                                SamValue::Float(*int as f64)
                            }
                            value => value.clone(),
                        },
                        None => SamValue::Float(f64::NAN),
                    }
                })
                .collect();
            (dtype, values)
        };

        let mut names = self.names.clone();
        let mut dtypes = Vec::with_capacity(names.len());
        let mut values = Vec::with_capacity(names.len());
        for column in 0..self.names.len() {
            let (dtype, product) = reindex(self, column);
            dtypes.push(dtype);
            values.push(product);
        }
        // Selecting a label takes every column of that label, so a name that `other`
        // holds twice comes four times, as in pandas.
        let mut columns_of: HashMap<&str, Vec<usize>> = HashMap::new();
        for (column, name) in other.names.iter().enumerate() {
            columns_of.entry(name.as_str()).or_default().push(column);
        }
        for label in &cols_to_keep {
            for &column in &columns_of[label.as_str()] {
                names.push(other.names[column].clone());
                let (dtype, product) = reindex(other, column);
                dtypes.push(dtype);
                values.push(product);
            }
        }
        (
            Self::new(parameters, names, dtypes, values),
            cols_to_keep.len(),
        )
    }
}
