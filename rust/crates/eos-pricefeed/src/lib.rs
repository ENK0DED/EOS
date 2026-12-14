//! The electricity price providers of EOS (`prediction/elecprice*.py`) and the price base
//! they share with the feed-in tariffs (`prediction/priceabc.py`), with plain Rust types.
//!
//! - [`priceabc`]: `PricePredictionProviderBase`: the slot size of a series, the forecast
//!   that extends a price history, the fees applied to the raw price;
//!
//! A provider is a function `update(sequence, inputs, transport)` over the
//! [`eos_data::sequence::DataSequence`] of its records (see `rust/PORTING.md`, section
//! "The electricity price providers (`eos-pricefeed`)").

mod fees;
pub mod priceabc;
pub mod training;

pub use eos_data::error::{DataError, Result};

pub mod elecprice;
pub mod elecpriceabc;
pub mod elecpriceakkudoktor;
pub mod elecpriceenergycharts;
pub mod elecpricerevision;
pub mod elecpricerevisionlive;
pub mod elecpricesmard;
pub mod elecpricetibber;
mod service;

pub use service::RequestCache;
