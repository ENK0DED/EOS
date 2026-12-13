//! The settings models of `akkudoktoreos/prediction`, one module per Python module.

pub mod elecfee;
pub mod elecfeefixed;
pub mod elecfeeimport;
pub mod elecprice;
pub mod elecpriceakkudoktor;
pub mod elecpriceenergycharts;
pub mod elecpricefixed;
pub mod elecpriceimport;
pub mod elecpricesmard;
pub mod elecpricetibber;
pub mod feedintariff;
pub mod feedintariffakkudoktor;
pub mod feedintariffdvhubonline;
pub mod feedintariffenergycharts;
pub mod feedintarifffixed;
pub mod feedintariffimport;
pub mod feedintariffsmard;
pub mod feedintarifftibber;
pub mod load;
pub mod loadakkudoktor;
pub mod loadimport;
pub mod loadvrm;
#[allow(
    clippy::module_inception,
    reason = "one module per Python module: `prediction/prediction.py`"
)]
pub mod prediction;
pub mod presence;
pub mod pvakkuadapt;
pub mod pvforecast;
pub mod pvforecastakkudoktorlocal;
pub mod pvforecastforecastsolar;
pub mod pvforecasthomeassistant;
pub mod pvforecastimport;
pub mod pvforecastpvlib;
pub mod pvforecastpvnode;
pub mod pvforecastsolcast;
pub mod pvforecastvrm;
pub mod weather;
pub mod weatherimport;
