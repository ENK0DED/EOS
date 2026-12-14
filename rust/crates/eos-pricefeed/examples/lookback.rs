//! Rolling-origin evaluation of the native price extrapolator on Energy-Charts data.
//! Supply a continuous hourly DE-LU price JSON file. The first 365 days are
//! reserved for training. Every subsequent second day starts a 48-hour holdout.

use eos_pricefeed::priceabc::predict;
use std::{error::Error, time::Instant};

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("expected an Energy-Charts file")?;
    let input: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
    let prices: Vec<f64> = serde_json::from_value(input["price"].clone())?;
    let timestamps: Vec<i64> = serde_json::from_value(input["unix_seconds"].clone())?;
    if prices.len() != timestamps.len()
        || prices.len() < 367 * 24
        || input["unit"] != "EUR / MWh"
        || !timestamps
            .windows(2)
            .all(|p| p[0].checked_add(3600) == Some(p[1]))
    {
        return Err("expected at least 367 continuous days of hourly EUR / MWh prices".into());
    }
    let per_wh: Vec<_> = prices.iter().map(|p| p / 1e6).collect();
    let windows = [35, 56, 90, 180, 365];
    let mut absolute_errors = [0.; 5];
    let mut hours = 0_u32;
    println!("origin,days,hour,actual_eur_mwh,forecast_eur_mwh,fit_us");
    for cut in (365 * 24..=prices.len() - 48).step_by(2 * 24) {
        hours += 48;
        for (error, days) in absolute_errors.iter_mut().zip(windows) {
            let start = Instant::now();
            let forecast = predict(&per_wh[cut - days * 24..cut], 48, 1)?;
            let elapsed = start.elapsed().as_micros();
            if forecast.len() != 48 || !forecast.iter().all(|p| p.is_finite()) {
                return Err("invalid forecast".into());
            }
            for (i, p) in forecast.iter().enumerate() {
                *error += (prices[cut + i] - p * 1e6).abs();
                println!(
                    "{},{days},{},{},{},{elapsed}",
                    timestamps[cut],
                    i + 1,
                    prices[cut + i],
                    p * 1e6
                );
            }
        }
    }
    for (days, total) in windows.into_iter().zip(absolute_errors) {
        eprintln!(
            "{days} days over {hours} hours, MAE {:.3} EUR/MWh",
            total / f64::from(hours)
        );
    }
    Ok(())
}
