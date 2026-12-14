//! Registry bindings for prediction/elecprice*.py and feedintariff*.py.
//! All settings, fees and request services come from the current update.
//! Only the residual-load engine needs state beyond the registry's records.

use eos_cache::log::Level;
use eos_config::{base::attr, config::ConfigEos, general::path_of};
use eos_data::{DataError, Result};
use eos_prediction::{Prediction, Update, request_config_context};
use eos_pricefeed::{
    RequestCache,
    elecpriceabc::{PriceInputs, State},
    elecpriceakkudoktor, elecpriceenergycharts, elecpricesmard, elecpricetibber,
};
use eos_pydantic::value::{ModelInstance, Value};
use eos_residualload::{
    cache::DataCache,
    engine::{Background, ResidualLoadEngine},
    provider::{self, ResidualLoadInputs},
};
use eos_tarifffeed::{
    akkudoktor,
    answers::{EnergyChartsElecPrice, UnixSeconds},
    common::{Horizon, date_text},
    dvhubonline, energycharts,
    feedintariff::ProviderState,
    tibber,
};
use std::{
    cell::{RefCell, RefMut},
    path::PathBuf,
    rc::Rc,
};

/// Access to the same worker-owned engine that issues price forecasts.
#[derive(Clone)]
pub struct PriceModels {
    engine: Rc<RefCell<Option<ResidualLoadEngine>>>,
    background: Option<Background>,
}

impl PriceModels {
    /// Open the active local cache if necessary. No network refresh is requested.
    pub fn engine(&self, config: &ConfigEos) -> Result<RefMut<'_, ResidualLoadEngine>> {
        let mut engine = self
            .engine
            .try_borrow_mut()
            .map_err(|_| DataError::runtime("Price model busy"))?;
        residual_engine(config, &mut engine, &self.background)?;
        RefMut::filter_map(engine, Option::as_mut)
            .map_err(|_| DataError::runtime("Missing price engine"))
    }
}

const FEED_IN_SMARD: &str = "FeedInTariffSMARD";

/// Register all network-backed market providers once per prediction registry.
/// Supply an owned transport for asynchronous model refresh. With None, refresh
/// uses the current update's borrowed transport and retry callback synchronously.
/// Fixed fees, fixed prices and imports remain owned by eos-prediction.
pub fn register(prediction: &mut Prediction, background: Option<Background>) -> Result<()> {
    register_with_models(prediction, background).map(drop)
}

/// Register providers and retain the price engine for native model management.
pub fn register_with_models(
    prediction: &mut Prediction,
    background: Option<Background>,
) -> Result<PriceModels> {
    let models = PriceModels {
        engine: Rc::default(),
        background,
    };
    for (id, settings) in [
        (elecpriceakkudoktor::PROVIDER_ID, "akkudoktor"),
        (elecpriceenergycharts::PROVIDER_ID, "energycharts"),
        (elecpricesmard::PROVIDER_ID, "smard"),
        (elecpricetibber::PROVIDER_ID, "tibber"),
        (provider::PROVIDER_ID, "smard"),
    ] {
        let models = models.clone();
        prediction.set_updater(id, move |u| price(u, settings, &models))?;
    }
    for id in [
        akkudoktor::PROVIDER_ID,
        dvhubonline::PROVIDER_ID,
        energycharts::PROVIDER_ID,
        FEED_IN_SMARD,
        tibber::PROVIDER_ID,
    ] {
        prediction.set_updater(id, tariff)?;
    }
    Ok(models)
}

fn settings<'a>(config: &'a ConfigEos, section: &str, key: &str) -> Result<&'a ModelInstance> {
    match config.section(section).and_then(|v| attr(v, key)) {
        Some(Value::Model(model)) => Ok(model),
        _ => Err(DataError::value(format!(
            "Missing {section}/{key} settings"
        ))),
    }
}

fn horizon(u: &Update<'_, '_>) -> Horizon {
    Horizon {
        ems_start: u.inputs.start.cloned(),
        hours: u.window.hours,
        timezone: u.base.sequence.settings.timezone.clone(),
    }
}

fn residual_engine<'a>(
    config: &ConfigEos,
    engine: &'a mut Option<ResidualLoadEngine>,
    background: &Option<Background>,
) -> Result<&'a mut ResidualLoadEngine> {
    let path = path_of(
        config
            .section("general")
            .and_then(|v| attr(v, "data_folder_path")),
    )
    .ok_or_else(|| DataError::value("Missing general/data_folder_path"))?;
    let folder = PathBuf::from(path.text).join("elecprice_residualload");
    if engine.as_ref().is_none_or(|e| e.cache.folder != folder) {
        // Do not leave an unbounded number of detached workers on folder changes.
        if let Some(old) = engine.as_mut() {
            old.wait();
        }
        *engine = Some(
            ResidualLoadEngine::new(DataCache::new(folder), background.clone())
                .map_err(|e| DataError::new(e.class, e.message))?,
        );
    }
    engine
        .as_mut()
        .ok_or_else(|| DataError::runtime("Missing residual-load engine"))
}

fn price(u: &mut Update<'_, '_>, name: &str, models: &PriceModels) -> Result<()> {
    let config = u.inputs.config;
    let transport = u.inputs.transport;
    let window = horizon(u);
    let mut state = State {
        highest_orig_datetime: u.highest_orig_datetime.clone(),
        update_datetime: u.base.update_datetime.clone(),
    };
    let mut prices = PriceInputs {
        cache: Some(u.inputs.cache),
        settings: settings(config, "elecprice", name)?,
        timezone: window.timezone.as_deref().unwrap_or("UTC"),
        start: u.inputs.start,
        hours: window.hours,
        force_update: u.force_update,
        fees: u.others.selected_sequence(config, "elecfee"),
        state: &mut state,
        wait: u.inputs.wait,
    };
    let sequence = &mut u.base.sequence;
    let result = match u.id {
        elecpriceakkudoktor::PROVIDER_ID => elecpriceakkudoktor::update_with_timezone(
            sequence,
            &mut prices,
            transport,
            window.timezone.as_deref(),
        ),
        elecpriceenergycharts::PROVIDER_ID => {
            elecpriceenergycharts::update(sequence, &mut prices, transport)
        }
        elecpricesmard::PROVIDER_ID => elecpricesmard::update(sequence, &mut prices, transport),
        elecpricetibber::PROVIDER_ID => elecpricetibber::update(sequence, &mut prices, transport),
        provider::PROVIDER_ID => {
            let mut engine = models.engine(config)?;
            let mut inputs = ResidualLoadInputs {
                prices: &mut prices,
                energy_charts: settings(config, "elecprice", "energycharts")?,
                engine: &mut engine,
            };
            let update = if models.background.is_some() {
                provider::update
            } else {
                provider::update_foreground
            };
            update(sequence, &mut inputs, transport).map(|fallback| {
                if let Some(reason) = fallback {
                    u.inputs.cache.log(
                        Level::Warning,
                        format!("ElecPriceResidualLoad: falling back to ETS ({reason})"),
                    );
                }
            })
        }
        _ => Err(DataError::value("Unknown electricity price provider")),
    };
    // A successful request may precede a failure parsing or storing its data.
    *u.highest_orig_datetime = state.highest_orig_datetime;
    u.base.update_datetime = state.update_datetime;
    result
}

fn tariff(u: &mut Update<'_, '_>) -> Result<()> {
    let mut state = ProviderState {
        highest_orig_datetime: u.highest_orig_datetime.clone(),
        update_datetime: u.base.update_datetime.clone(),
    };
    let result = update_tariff(u, &mut state);
    *u.highest_orig_datetime = state.highest_orig_datetime;
    u.base.update_datetime = state.update_datetime;
    result
}

fn update_tariff(u: &mut Update<'_, '_>, state: &mut ProviderState) -> Result<()> {
    let config = u.inputs.config;
    let horizon = horizon(u);
    let transport = u.inputs.transport;
    let wait = u.inputs.wait;
    let sleep = |seconds: i64| wait(seconds as u64);
    let cache = |paths: &[&str]| -> Result<RequestCache<'_>> {
        Ok(RequestCache {
            registry: Some(u.inputs.cache),
            force_update: u.force_update,
            context: request_config_context(config, paths)?,
        })
    };
    let sequence = &mut u.base.sequence;
    let text = |model: &ModelInstance, key: &str| {
        model
            .get(key)
            .and_then(Value::as_str_like)
            .map(str::to_owned)
    };
    match u.id {
        akkudoktor::PROVIDER_ID => akkudoktor::update_cached(
            sequence,
            &horizon,
            state,
            transport,
            &sleep,
            u.others.selected_sequence(config, "elecfee"),
            cache(&["general/timezone", "prediction/hours"])?,
        ),
        dvhubonline::PROVIDER_ID => {
            let dv = settings(config, "feedintariff", "dvhubonline")?;
            let inputs = dvhubonline::DvhubOnlineInputs {
                base_url: text(dv, "base_url")
                    .ok_or_else(|| DataError::value("Missing dvhub.online base URL"))?,
                zone: text(dv, "zone")
                    .ok_or_else(|| DataError::value("Missing dvhub.online zone"))?,
                horizon,
            };
            dvhubonline::update_cached(
                sequence,
                &inputs,
                state,
                transport,
                &sleep,
                u.others.selected_sequence(config, "elecfee"),
                cache(&["feedintariff/dvhubonline"])?,
            )
        }
        tibber::PROVIDER_ID => {
            let model = settings(config, "elecprice", "tibber")?;
            let inputs = tibber::TibberInputs {
                access_token: text(model, "access_token"),
                home_id: text(model, "home_id"),
                horizon,
            };
            tibber::update_cached(
                sequence,
                &inputs,
                state,
                transport,
                u.others.selected_sequence(config, "elecfee"),
                cache(&["elecprice/tibber/access_token"])?,
            )
        }
        energycharts::PROVIDER_ID | FEED_IN_SMARD => {
            let smard = settings(config, "elecprice", "smard")?;
            let inputs = energycharts::EnergyChartsInputs {
                horizon,
                bidding_zone: text(
                    settings(config, "feedintariff", "energycharts")?,
                    "bidding_zone",
                ),
                direct_marketing_enabled: matches!(
                    config
                        .section("feedintariff")
                        .and_then(|v| attr(v, "direct_marketing_enabled")),
                    Some(Value::Bool(true))
                ),
                elecprice_provider: config
                    .section("elecprice")
                    .and_then(|v| attr(v, "provider"))
                    .and_then(Value::as_str_like)
                    .map(str::to_owned),
                elecprice_zone: text(
                    settings(config, "elecprice", "energycharts")?,
                    "bidding_zone",
                )
                .unwrap_or_default(),
                smard_region: text(smard, "region").unwrap_or_default(),
                force_update: u.force_update,
            };
            let mirror = energycharts::mirror_prices(
                &inputs,
                u.others.selected_sequence(config, "elecprice"),
            )?;
            let fees = u.others.selected_sequence(config, "elecfee");
            if u.id == energycharts::PROVIDER_ID {
                return energycharts::update_from(
                    sequence,
                    &inputs,
                    state,
                    fees,
                    mirror,
                    |from, state| {
                        let values = energycharts::request_cached(
                            &inputs,
                            from,
                            state,
                            transport,
                            &sleep,
                            cache(&["feedintariff/energycharts", "prediction/hours"])?,
                        )?;
                        energycharts::parse_data(&values, &inputs.horizon)
                    },
                );
            }
            // FeedInTariffSMARD delegates to the ElecPriceSMARD singleton.
            // A fresh fetch therefore updates the purchase provider's timestamp.
            let mut source = State::default();
            let result =
                energycharts::update_from(sequence, &inputs, state, fees, mirror, |from, _| {
                    let mut prices = PriceInputs {
                        cache: Some(u.inputs.cache),
                        settings: smard,
                        timezone: inputs.horizon.timezone.as_deref().unwrap_or("UTC"),
                        start: u.inputs.start,
                        hours: inputs.horizon.hours,
                        force_update: u.force_update,
                        fees: None,
                        state: &mut source,
                        wait,
                    };
                    let data = elecpricesmard::request_forecast(
                        &mut prices,
                        Some(&date_text(Some(from))?),
                        transport,
                    )?;
                    energycharts::parse_data(
                        &EnergyChartsElecPrice {
                            unix_seconds: data
                                .unix_seconds
                                .into_iter()
                                .map(UnixSeconds::Int)
                                .collect(),
                            price: data.price,
                        },
                        &inputs.horizon,
                    )
                });
            if source.update_datetime.is_some() {
                u.others
                    .provider_by_id(elecpricesmard::PROVIDER_ID)?
                    .update_datetime = source.update_datetime;
            }
            result
        }
        _ => Err(DataError::value("Unknown feed-in provider")),
    }
}
