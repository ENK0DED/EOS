//! Registry bindings for prediction/elecprice*.py and feedintariff*.py.
//! All settings, fees and request services come from the current update.
//! The model handle retains the residual-load engine, the last training window per feed
//! and what each provider knows about its source: the market of its stored prices and the
//! pause after an outage. Like the last published slots, that lasts as long as the registry.

use eos_config::{base::attr, config::ConfigEos, general::path_of};
use eos_data::{DataError, Result};
use eos_prediction::{Prediction, Update, request_config_context};
use eos_pricefeed::training::Extrapolation;
pub use eos_pricefeed::training::TrainingWindow;
use eos_pricefeed::{
    RequestCache,
    elecpriceabc::{PriceInputs, State},
    elecpriceakkudoktor, elecpriceenergycharts, elecpricesmard, elecpricetibber,
    priceabc::SourceState,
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
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
};

struct Fit {
    generation: u64,
    window: TrainingWindow,
}

/// Access to the same worker-owned engine that issues price forecasts.
#[derive(Clone)]
pub struct PriceModels {
    engine: Rc<RefCell<Option<ResidualLoadEngine>>>,
    background: Option<Background>,
    training: Rc<RefCell<HashMap<String, Fit>>>,
    sources: Rc<RefCell<HashMap<String, SourceState>>>,
}

impl PriceModels {
    /// Last extrapolation for the active provider settings. A covered
    /// horizon, direct mirror or failed update clears the previous window.
    pub fn training(&self, provider: &str, config: &ConfigEos) -> Option<TrainingWindow> {
        self.training
            .borrow()
            .get(provider)
            .filter(|fit| fit.generation == config.settings_generation())
            .map(|fit| fit.window)
    }

    /// The source state of a provider, the default before its first update.
    fn source(&self, provider: &str) -> SourceState {
        self.sources
            .borrow()
            .get(provider)
            .cloned()
            .unwrap_or_default()
    }

    /// Keep the source state, also of a failed update.
    fn keep_source(&self, provider: &str, source: SourceState) {
        self.sources
            .borrow_mut()
            .insert(provider.to_owned(), source);
    }

    fn update(
        &self,
        u: &mut Update<'_, '_>,
        run: impl FnOnce(&mut Update<'_, '_>, &mut Extrapolation) -> Result<()>,
    ) -> Result<()> {
        self.training.borrow_mut().remove(u.id);
        let mut training = training_policy(u.inputs.config.section("prediction"))?;
        run(u, &mut training)?;
        if let Some(window) = training.window() {
            self.training.borrow_mut().insert(
                u.id.to_owned(),
                Fit {
                    generation: u.inputs.config.settings_generation(),
                    window,
                },
            );
        }
        Ok(())
    }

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

fn training_policy(prediction: Option<&Value>) -> Result<Extrapolation> {
    match prediction.and_then(|v| attr(v, "price_lookback_days")) {
        Some(Value::Int(days)) => Extrapolation::new(days.as_i64().unwrap_or(0)),
        None => Ok(Extrapolation::default()),
        _ => Err(DataError::value(
            "Expected an integer for prediction.price_lookback_days",
        )),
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
        training: Rc::default(),
        sources: Rc::default(),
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
        prediction.set_updater(id, move |u| {
            models.update(u, |u, training| price(u, settings, &models, training))
        })?;
    }
    for id in [
        akkudoktor::PROVIDER_ID,
        dvhubonline::PROVIDER_ID,
        energycharts::PROVIDER_ID,
        FEED_IN_SMARD,
        tibber::PROVIDER_ID,
    ] {
        let models = models.clone();
        prediction.set_updater(id, move |u| {
            models.update(u, |u, training| tariff(u, &models, training))
        })?;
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

fn price(
    u: &mut Update<'_, '_>,
    name: &str,
    models: &PriceModels,
    training: &mut Extrapolation,
) -> Result<()> {
    let config = u.inputs.config;
    let transport = u.inputs.transport;
    let window = horizon(u);
    let mut state = State {
        highest_orig_datetime: u.highest_orig_datetime.clone(),
        update_datetime: u.base.update_datetime.clone(),
        source: models.source(u.id),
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
        elecpriceakkudoktor::PROVIDER_ID => elecpriceakkudoktor::update_with_training(
            sequence,
            &mut prices,
            transport,
            window.timezone.as_deref(),
            training,
        ),
        elecpriceenergycharts::PROVIDER_ID => elecpriceenergycharts::update_with_training(
            sequence,
            &mut prices,
            transport,
            elecpriceenergycharts::request_forecast,
            training,
        ),
        elecpricesmard::PROVIDER_ID => elecpriceenergycharts::update_with_training(
            sequence,
            &mut prices,
            transport,
            elecpricesmard::request_forecast,
            training,
        ),
        elecpricetibber::PROVIDER_ID => {
            elecpricetibber::update_with_training(sequence, &mut prices, transport, training)
        }
        provider::PROVIDER_ID => {
            let mut engine = models.engine(config)?;
            let mut inputs = ResidualLoadInputs {
                prices: &mut prices,
                energy_charts: settings(config, "elecprice", "energycharts")?,
                engine: &mut engine,
            };
            provider::update_with_training(
                sequence,
                &mut inputs,
                transport,
                training,
                models.background.is_some(),
            )
            .map(|fallback| {
                if let Some(reason) = fallback {
                    eos_log::warning!(
                        "prediction.elecpriceresidualload",
                        "ElecPriceResidualLoad: falling back to ETS ({reason})"
                    );
                }
            })
        }
        _ => Err(DataError::value("Unknown electricity price provider")),
    };
    // A successful request may precede a failure parsing or storing its data.
    *u.highest_orig_datetime = state.highest_orig_datetime;
    u.base.update_datetime = state.update_datetime;
    models.keep_source(u.id, state.source);
    result
}

fn tariff(
    u: &mut Update<'_, '_>,
    models: &PriceModels,
    training: &mut Extrapolation,
) -> Result<()> {
    let mut state = ProviderState {
        highest_orig_datetime: u.highest_orig_datetime.clone(),
        update_datetime: u.base.update_datetime.clone(),
        source: models.source(u.id),
    };
    let result = update_tariff(u, models, &mut state, training);
    *u.highest_orig_datetime = state.highest_orig_datetime;
    u.base.update_datetime = state.update_datetime;
    models.keep_source(u.id, state.source);
    result
}

/// `elec_provider._holds_other_market(elec_provider._market())` of the active purchase
/// price provider. Its prices are of another market until its next successful update.
fn purchase_holds_other_market(config: &ConfigEos, models: &PriceModels) -> Result<bool> {
    let provider = config
        .section("elecprice")
        .and_then(|v| attr(v, "provider"))
        .and_then(Value::as_str_like);
    let name = match provider {
        Some(elecpriceenergycharts::PROVIDER_ID) => "energycharts",
        Some(elecpricesmard::PROVIDER_ID | provider::PROVIDER_ID) => "smard",
        _ => return Ok(false),
    };
    let market = elecpriceenergycharts::market(settings(config, "elecprice", name)?);
    Ok(models
        .source(provider.unwrap_or_default())
        .holds_other(&market))
}

fn update_tariff(
    u: &mut Update<'_, '_>,
    models: &PriceModels,
    state: &mut ProviderState,
    training: &mut Extrapolation,
) -> Result<()> {
    let config = u.inputs.config;
    let horizon = horizon(u);
    let transport = u.inputs.transport;
    let wait = u.inputs.wait;
    let sleep = |seconds: i64| wait(seconds as u64);
    let cache = |paths: &[&str], force_update| -> Result<RequestCache<'_>> {
        Ok(RequestCache {
            registry: Some(u.inputs.cache),
            force_update,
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
        akkudoktor::PROVIDER_ID => akkudoktor::update_with_training(
            sequence,
            &horizon,
            state,
            u.others.selected_sequence(config, "elecfee"),
            |state| {
                akkudoktor::request_cached(
                    &horizon,
                    state,
                    transport,
                    &sleep,
                    cache(&["general/timezone", "prediction/hours"], u.force_update)?,
                )
            },
            training,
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
                cache(&["feedintariff/dvhubonline"], u.force_update)?,
            )
        }
        tibber::PROVIDER_ID => {
            let model = settings(config, "elecprice", "tibber")?;
            let inputs = tibber::TibberInputs {
                access_token: text(model, "access_token"),
                home_id: text(model, "home_id"),
                horizon,
            };
            tibber::update_with_training(
                sequence,
                &inputs,
                state,
                transport,
                u.others.selected_sequence(config, "elecfee"),
                cache(&["elecprice/tibber/access_token"], u.force_update)?,
                training,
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
                smard_filter_id: match smard.get("filter_id") {
                    Some(Value::Int(id)) => id.as_i64().unwrap_or_default(),
                    _ => energycharts::SMARD_DAY_AHEAD_FILTER_ID,
                },
                smard: u.id == FEED_IN_SMARD,
                purchase_holds_other_market: purchase_holds_other_market(config, models)?,
                force_update: u.force_update,
            };
            let mirror = energycharts::mirror_prices(
                &inputs,
                state,
                u.others.selected_sequence(config, "elecprice"),
            )?;
            let fees = u.others.selected_sequence(config, "elecfee");
            if u.id == energycharts::PROVIDER_ID {
                return energycharts::update_with_training(
                    sequence,
                    &inputs,
                    state,
                    fees,
                    mirror,
                    |from, force, state| {
                        let values = energycharts::request_cached(
                            &inputs,
                            from,
                            state,
                            transport,
                            &sleep,
                            cache(&["feedintariff/energycharts", "prediction/hours"], force)?,
                        )?;
                        energycharts::parse_data(&values, &inputs.horizon)
                    },
                    training,
                );
            }
            // FeedInTariffSMARD delegates to the ElecPriceSMARD singleton.
            // A fresh fetch therefore updates the purchase provider's timestamp.
            let mut source = State::default();
            let result = energycharts::update_with_training(
                sequence,
                &inputs,
                state,
                fees,
                mirror,
                |from, force, _| {
                    let mut prices = PriceInputs {
                        cache: Some(u.inputs.cache),
                        settings: smard,
                        timezone: inputs.horizon.timezone.as_deref().unwrap_or("UTC"),
                        start: u.inputs.start,
                        hours: inputs.horizon.hours,
                        force_update: force,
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
                },
                training,
            );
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

#[cfg(test)]
mod tests {
    use super::*;
    use eos_pydantic::value::Dict;

    #[test]
    fn native_lookback_is_validated_independently_of_retention() {
        let section = |days| {
            Value::Dict(Dict::from_str_pairs(vec![
                ("historic_hours".into(), Value::from(3 * 365 * 24)),
                ("price_lookback_days".into(), days),
            ]))
        };
        for days in [1, 35, 56, 90, 180, 365] {
            let policy = training_policy(Some(&section(Value::from(days)))).unwrap();
            assert_eq!(policy.lookback_days(), days);
        }
        assert_eq!(training_policy(None).unwrap().lookback_days(), 35);
        for invalid in [
            Value::from(-1),
            Value::from(0),
            Value::from(366),
            Value::from("35"),
        ] {
            assert!(training_policy(Some(&section(invalid))).is_err());
        }
    }
}
