//! The module and inverter databases of SAM as pvlib reads them:
//! `pvlib/pvsystem.py:retrieve_sam`, `_parse_raw_sam_df` and
//! `_normalize_sam_product_names`, with the part of `pandas.read_csv` they rely on.
//!
//! pvlib returns a data frame with one column per product and one row per parameter. The
//! values of a column are Python ints, floats and strings: pandas infers a type for each
//! parameter of a file, and a database merged from several files holds the type of the
//! file a product came from. [`SamValue`] keeps that.

use std::collections::{HashMap, HashSet};

/// One value of a database.
#[derive(Debug, Clone, PartialEq)]
pub enum SamValue {
    /// A Python int: a parameter whose values in the file are all whole numbers.
    Int(i64),
    /// A Python float. A value that is missing in the file is NaN, also for a parameter
    /// that holds text.
    Float(f64),
    /// A Python bool: a parameter whose values in the file are all `True` or `False`.
    Bool(bool),
    /// Text.
    Str(Box<str>),
}

impl SamValue {
    /// Returns the value as a float where Python computes with it: ints and floats.
    #[must_use]
    pub fn number(&self) -> Option<f64> {
        match self {
            #[expect(clippy::cast_precision_loss, reason = "parameters are far below 2^53")]
            Self::Int(value) => Some(*value as f64),
            Self::Float(value) => Some(*value),
            Self::Bool(_) | Self::Str(_) => None,
        }
    }
}

/// What makes a file unreadable as a SAM database.
///
/// `Display` is the message of the exception pandas or pvlib raises, except for
/// [`SamError::ImplicitIndex`] and [`SamError::NameMissing`]: those files pandas reads
/// in a way the port does not follow (see [`SamDatabase::parse`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SamError {
    /// The file has no header line (`pandas.errors.EmptyDataError`).
    Empty,
    /// The first line of data has more fields than the header. pandas then takes the
    /// first column as an index without a name; the port does not.
    ImplicitIndex {
        /// Number of the line in the file, from 1.
        line: usize,
    },
    /// A later line has more fields than the header (`pandas.errors.ParserError`).
    TooManyFields {
        /// Number of the line in the file, from 1.
        line: usize,
        /// Fields of the header.
        expected: usize,
        /// Fields of the line.
        found: usize,
    },
    /// The first column holds numbers or truth values instead of product names
    /// (`AttributeError` of the `.str` accessor in pvlib). The value is the kind of the
    /// column as pandas names it: `integer`, `floating` or `boolean`.
    NamesNotText(&'static str),
    /// A product has no name. pandas labels it NaN; the port does not.
    NameMissing,
}

impl SamError {
    /// Returns the name of the Python exception class, `None` where the reference
    /// raises none.
    #[must_use]
    pub fn kind(&self) -> Option<&'static str> {
        match self {
            Self::Empty => Some("EmptyDataError"),
            Self::TooManyFields { .. } => Some("ParserError"),
            Self::NamesNotText(_) => Some("AttributeError"),
            Self::ImplicitIndex { .. } | Self::NameMissing => None,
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
            Self::NamesNotText(kind) => {
                write!(
                    formatter,
                    "Can only use .str accessor with string values, not {kind}"
                )
            }
            Self::ImplicitIndex { line } => write!(
                formatter,
                "line {line} has more fields than the header: an index without a name is not supported"
            ),
            Self::NameMissing => formatter.write_str("a product has no name"),
        }
    }
}

impl std::error::Error for SamError {}

/// The strings `pandas.read_csv` reads as a missing value.
const NA_VALUES: [&str; 19] = [
    "", "#N/A", "#N/A N/A", "#NA", "-1.#IND", "-1.#QNAN", "-NaN", "-nan", "1.#IND", "1.#QNAN",
    "<NA>", "N/A", "NA", "NULL", "NaN", "None", "n/a", "nan", "null",
];

/// Returns the fields of one line of a CSV file as the tokenizer of pandas splits it:
/// separated by commas; a field that starts with a double quote runs to the closing one
/// and may hold commas and doubled quotes; a quote inside an unquoted field is text.
fn split_line(line: &str) -> Vec<String> {
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        Start,
        Unquoted,
        Quoted,
        QuoteInQuoted,
    }
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut state = State::Start;
    for character in line.chars() {
        state = match (state, character) {
            (State::Start, '"') => State::Quoted,
            (State::Quoted, '"') => State::QuoteInQuoted,
            (State::Quoted, other) => {
                field.push(other);
                State::Quoted
            }
            (State::QuoteInQuoted, '"') => {
                field.push('"');
                State::Quoted
            }
            (_, ',') => {
                fields.push(std::mem::take(&mut field));
                State::Start
            }
            (_, other) => {
                field.push(other);
                State::Unquoted
            }
        };
    }
    fields.push(field);
    fields
}

/// Returns a token as the int pandas reads: digits with an optional sign, blanks around.
fn parse_int(token: &str) -> Option<i64> {
    token
        .trim_matches(|character: char| character.is_ascii_whitespace())
        .parse()
        .ok()
}

/// Returns a token as the float pandas reads: a decimal number with optional exponent or
/// an infinity, blanks around.
///
/// pandas converts with its own routine, which is not correctly rounded for every input.
/// It agrees with the correctly rounded conversion used here on every number of the files
/// of the reference (golden cases `pvlib/pvsystem/retrieve_sam`).
fn parse_float(token: &str) -> Option<f64> {
    let token = token.trim_matches(|character: char| character.is_ascii_whitespace());
    let unsigned = token.strip_prefix(['+', '-']).unwrap_or(token);
    if unsigned.eq_ignore_ascii_case("nan") {
        // Only the spellings of NA_VALUES are missing values; any other is text.
        return None;
    }
    token.parse().ok()
}

/// Returns a token as the bool pandas reads.
fn parse_bool(token: &str) -> Option<bool> {
    match token {
        "True" | "TRUE" | "true" => Some(true),
        "False" | "FALSE" | "false" => Some(false),
        _ => None,
    }
}

/// Returns the values of one column of a file with the type pandas infers for it: int64 if
/// every token is a whole number, else float64, else bool, else text. A missing value
/// makes an int column a float column.
fn infer_column(tokens: &[Option<&str>]) -> Vec<SamValue> {
    let missing = |token: &Option<&str>| token.is_none_or(|text| NA_VALUES.contains(&text));
    let present: Vec<&str> = tokens
        .iter()
        .filter(|token| !missing(token))
        .map(|token| token.unwrap_or(""))
        .collect();
    let nan = || SamValue::Float(f64::NAN);
    let convert = |value: &dyn Fn(&str) -> SamValue| -> Vec<SamValue> {
        tokens
            .iter()
            .map(|token| {
                if missing(token) {
                    nan()
                } else {
                    value(token.unwrap_or(""))
                }
            })
            .collect()
    };

    if present.len() == tokens.len() && present.iter().all(|token| parse_int(token).is_some()) {
        return convert(&|token| SamValue::Int(parse_int(token).unwrap_or_default()));
    }
    if present.iter().all(|token| parse_float(token).is_some()) {
        return convert(&|token| SamValue::Float(parse_float(token).unwrap_or(f64::NAN)));
    }
    if present.iter().all(|token| parse_bool(token).is_some()) {
        return convert(&|token| SamValue::Bool(parse_bool(token).unwrap_or_default()));
    }
    convert(&|token| SamValue::Str(token.into()))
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
    /// The values of each product, one per parameter.
    values: Vec<Vec<SamValue>>,
    /// The first column of each name.
    first: HashMap<String, usize>,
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

impl SamDatabase {
    /// Builds a database from its parts.
    fn new(parameters: Vec<String>, names: Vec<String>, values: Vec<Vec<SamValue>>) -> Self {
        let mut first = HashMap::with_capacity(names.len());
        for (column, name) in names.iter().enumerate() {
            first.entry(name.clone()).or_insert(column);
        }
        Self {
            parameters,
            names,
            values,
            first,
        }
    }

    /// Returns a database of products given as name and values, one value per parameter:
    /// `pd.DataFrame` of columns.
    ///
    /// # Panics
    ///
    /// If a product does not have one value per parameter.
    #[must_use]
    pub fn from_models(parameters: Vec<String>, models: Vec<(String, Vec<SamValue>)>) -> Self {
        assert!(
            models
                .iter()
                .all(|(_, values)| values.len() == parameters.len()),
            "every product has one value per parameter"
        );
        let (names, values) = models.into_iter().unzip();
        Self::new(parameters, names, values)
    }

    /// Returns `pvlib/pvsystem.py:_parse_raw_sam_df` of the text of a SAM library file:
    /// `pandas.read_csv(file, index_col=0, skiprows=[1, 2])`, spaces in the parameter
    /// names replaced by underscores, the product names normalized, transposed.
    ///
    /// Of `read_csv` this reads what the files of SAM need: lines ending in `\n` or
    /// `\r\n`, fields separated by commas and optionally in double quotes, blank lines
    /// skipped, the default strings for missing values, a type per column.
    ///
    /// Three kinds of files pandas reads otherwise; none of the files of the reference
    /// is one. Header names that repeat are not renamed (pandas: `A`, `A.1`). A first
    /// line of data with more fields than the header is an error (pandas takes its first
    /// column as an index without a name), and so is a product without a name (pandas
    /// labels it NaN).
    ///
    /// # Errors
    ///
    /// See [`SamError`].
    pub fn parse(csv: &str) -> Result<Self, SamError> {
        let mut header: Option<Vec<String>> = None;
        let mut rows: Vec<Vec<String>> = Vec::new();
        for (number, line) in csv.split('\n').enumerate() {
            // skiprows=[1, 2]: the units and the names of the SAM variables.
            if number == 1 || number == 2 {
                continue;
            }
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.is_empty() {
                continue;
            }
            let fields = split_line(line);
            match &header {
                None => header = Some(fields),
                Some(header) if fields.len() > header.len() && rows.is_empty() => {
                    return Err(SamError::ImplicitIndex { line: number + 1 });
                }
                Some(header) if fields.len() > header.len() => {
                    return Err(SamError::TooManyFields {
                        line: number + 1,
                        expected: header.len(),
                        found: fields.len(),
                    });
                }
                Some(_) => rows.push(fields),
            }
        }
        let header = header.ok_or(SamError::Empty)?;

        // The index column: the names of the products, which must be text.
        let name_tokens: Vec<Option<&str>> = rows
            .iter()
            .map(|row| row.first().map(String::as_str))
            .collect();
        let name_values = infer_column(&name_tokens);
        let text = name_values
            .iter()
            .any(|value| matches!(value, SamValue::Str(_)));
        let mut names = Vec::with_capacity(rows.len());
        for value in name_values {
            match value {
                SamValue::Str(name) => names.push(normalize_sam_product_name(&name)),
                // A column of text with an empty cell.
                _ if text => return Err(SamError::NameMissing),
                SamValue::Int(_) => return Err(SamError::NamesNotText("integer")),
                SamValue::Float(_) => return Err(SamError::NamesNotText("floating")),
                SamValue::Bool(_) => return Err(SamError::NamesNotText("boolean")),
            }
        }

        let parameters: Vec<String> = header
            .iter()
            .skip(1)
            .map(|name| name.replace(' ', "_"))
            .collect();
        let mut values: Vec<Vec<SamValue>> = (0..rows.len())
            .map(|_| Vec::with_capacity(parameters.len()))
            .collect();
        for field in 1..header.len() {
            let tokens: Vec<Option<&str>> = rows
                .iter()
                .map(|row| row.get(field).map(String::as_str))
                .collect();
            for (product, value) in values.iter_mut().zip(infer_column(&tokens)) {
                product.push(value);
            }
        }
        Ok(Self::new(parameters, names, values))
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

    /// Returns the product of a name: `database[name]`. Of products with the same name
    /// the first one, where pandas would return a frame of all of them.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<SamModel<'_>> {
        self.first.get(name).map(|&column| SamModel {
            database: self,
            column,
        })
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
        let mut values = Vec::new();
        for (name, product) in self.names.iter().zip(&self.values) {
            if seen.insert(name.as_str()) {
                names.push(name.clone());
                values.push(product.clone());
            }
        }
        Self::new(self.parameters.clone(), names, values)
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
    /// product has NaN for a parameter its file does not hold.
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
        let reindex = |database: &Self, product: &[SamValue]| -> Vec<SamValue> {
            parameters
                .iter()
                .map(|parameter| {
                    match database
                        .parameters
                        .iter()
                        .position(|name| name == parameter)
                    {
                        Some(row) => product[row].clone(),
                        None => SamValue::Float(f64::NAN),
                    }
                })
                .collect()
        };

        let mut names = self.names.clone();
        let mut values: Vec<Vec<SamValue>> = self
            .values
            .iter()
            .map(|product| reindex(self, product))
            .collect();
        // Selecting a label takes every column of that label, so a name that `other`
        // holds twice comes four times, as in pandas.
        let mut columns_of: HashMap<&str, Vec<usize>> = HashMap::new();
        for (column, name) in other.names.iter().enumerate() {
            columns_of.entry(name.as_str()).or_default().push(column);
        }
        for label in &cols_to_keep {
            for &column in &columns_of[label.as_str()] {
                names.push(other.names[column].clone());
                values.push(reindex(other, &other.values[column]));
            }
        }
        (Self::new(parameters, names, values), cols_to_keep.len())
    }
}
