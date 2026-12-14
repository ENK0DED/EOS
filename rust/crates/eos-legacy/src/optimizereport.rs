//! Single-page PDF of `server/rest/optimizereport.py:optimization_report`.
use eos_optimization::{Result, solution::PlanningOutcome};
use eos_time::datetime::DateTime;
use std::sync::OnceLock;

/// One publication owns its summary and cache. No forecasts, plans or borrowed
/// device settings need to survive until the first PDF request.
pub(crate) struct Report {
    start: DateTime,
    interval_seconds: i64,
    slots: usize,
    import_wh: f64,
    export_wh: f64,
    cost_eur: f64,
    revenue_eur: f64,
    losses_wh: f64,
    objective_eur: f64,
    hourly: bool,
    bytes: OnceLock<Vec<u8>>,
}

impl Report {
    pub(crate) fn new(outcome: &PlanningOutcome<'_>, hourly: bool) -> Self {
        let result = &outcome.result;
        let grid = &outcome.task.grid;
        Self {
            start: grid.start.clone(),
            interval_seconds: grid.interval_seconds,
            slots: outcome.task.problem.slots(),
            import_wh: result.grid_import_wh.iter().sum(),
            export_wh: result.grid_export_wh.iter().sum(),
            cost_eur: result.total_cost_eur,
            revenue_eur: result.total_revenue_eur,
            losses_wh: result.total_losses_wh,
            objective_eur: outcome.breakdown.total_eur,
            hourly,
            bytes: OnceLock::new(),
        }
    }

    pub(crate) fn pdf(&self) -> Result<&[u8]> {
        if let Some(bytes) = self.bytes.get() {
            return Ok(bytes);
        }
        // The worker serializes requests. Cache only a successful render.
        let bytes = optimization_report(self)?;
        Ok(self.bytes.get_or_init(|| bytes))
    }
}

fn optimization_report(report: &Report) -> Result<Vec<u8>> {
    let mut lines = vec![
        "EOS optimization report (OHMRAKEL42)".to_owned(),
        format!("Start: {}", report.start.isoformat('T')?),
        format!("Slot duration: {} seconds", report.interval_seconds),
        format!("Simulated slots: {}", report.slots),
        format!("Grid import: {:.3} kWh", report.import_wh / 1000.0),
        format!("Grid export: {:.3} kWh", report.export_wh / 1000.0),
        format!("Costs: {:.4} EUR", report.cost_eur),
        format!("Feed-in revenue: {:.4} EUR", report.revenue_eur),
        format!("Losses: {:.1} Wh", report.losses_wh),
        format!("Objective: {:.4} EUR", report.objective_eur),
        String::new(),
        "This report endpoint is deprecated.".to_owned(),
    ];
    let footer = if report.hourly {
        [
            "Read controls and result series in the response from POST /optimize.",
            "For configuration-based runs, use EOSdash or the energy-management APIs.",
        ]
    } else {
        [
            "View schedules and series in EOSdash or use the energy-management plan",
            "and optimization solution JSON APIs.",
        ]
    };
    lines.extend(footer.map(str::to_owned));
    let mut stream = String::from("BT /F1 12 Tf 52 780 Td 19 TL\n");
    for line in lines {
        let escaped = line
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        stream.push_str(&format!("({escaped}) Tj T*\n"));
    }
    stream.push_str("ET\n");
    let content = format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len());
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &content,
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = String::new();
    for (i, obj) in objects.iter().enumerate() {
        offsets.push_str(&format!("{:010} 00000 n \n", pdf.len()));
        pdf.push_str(&format!("{} 0 obj\n{obj}\nendobj\n", i + 1));
    }
    let xref = pdf.len();
    let size = objects.len() + 1;
    pdf.push_str(&format!("xref\n0 {size}\n0000000000 65535 f \n{offsets}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"));
    Ok(pdf.into_bytes())
}

#[cfg(test)]
mod tests {
    use crate::{Legacy, hourly_request, optimizecompat::hourly_task};
    use eos_optimization::planner::{PlanningRun, run_planning};
    use eos_pydantic::model::model_validate_json;
    use eos_time::{
        datetimeutil::{Formatted, Input, to_datetime},
        tz::fixed,
    };

    fn cached(report: &Option<super::Report>) -> Option<&Vec<u8>> {
        report.as_ref().unwrap().bytes.get()
    }

    #[test]
    fn reports_render_once_per_successful_publication() {
        let Formatted::Value(start) = to_datetime(
            &Input::Str("2026-09-16T00:00:00+02:00".into()),
            &Input::Bool(false),
            &Input::Str("Europe/Berlin".into()),
            false,
            false,
        )
        .unwrap() else {
            panic!()
        };
        let body = model_validate_json(
            hourly_request(),
            r#"{
            "ems":{"pv_forecast_wh":[0,0],"total_load":[100,200],
                   "electricity_price_per_wh":[0.001,0.001],
                   "feed_in_tariff_per_wh":0,"price_per_wh_battery":0},
            "inverter":{"device_id":"solar","max_power_wh":5000},
            "pv_battery":null,"ev":null
        }"#,
            None,
        )
        .unwrap();
        let (task, _) = hourly_task(&body, &start).unwrap();
        let mut outcome = run_planning(
            task,
            PlanningRun {
                previous: None,
                changed_devices: &[],
                plan_ttl_seconds: 1800,
                clock: None,
            },
        )
        .unwrap();
        let mut state = Legacy::default();
        state.before_publish(&outcome, None).unwrap();
        state.optimize_hourly(&body, &start, Some(0)).unwrap();
        assert!(cached(&state.hourly_report).is_none());
        assert!(cached(&state.configured_report).is_none());

        let first = state.hourly_pdf().unwrap().unwrap().to_vec();
        // Poison only the source after a cache hit would be possible. Any
        // second render would now fail, even if its output were discarded.
        state.hourly_report.as_mut().unwrap().start.tz = Some(fixed(86400, None));
        assert_eq!(state.hourly_pdf().unwrap().unwrap(), first);
        assert!(cached(&state.configured_report).is_none());
        let configured = state.configured_pdf().unwrap().unwrap().to_vec();
        state.configured_report.as_mut().unwrap().start.tz = Some(fixed(86400, None));
        assert!(state.optimize_hourly(&body, &start, Some(2)).is_err());
        assert_eq!(cached(&state.hourly_report), Some(&first));

        state.optimize_hourly(&body, &start, Some(1)).unwrap();
        assert!(cached(&state.hourly_report).is_none());
        // A failure on the new hourly summary leaves the valid JSON and the
        // configured cache alone. A later GET can retry.
        let timestamp = state.hourly_report.as_ref().unwrap().start.clone();
        state.hourly_report.as_mut().unwrap().start.tz = Some(fixed(86400, None));
        assert_eq!(state.hourly_pdf().unwrap_err().class, "ValueError");
        assert!(state.genetic0().unwrap().is_some());
        assert_eq!(state.configured_pdf().unwrap().unwrap(), configured);
        state.hourly_report.as_mut().unwrap().start = timestamp;
        let second = state.hourly_pdf().unwrap().unwrap().to_vec();
        assert_ne!(second, first);

        // A genuine isoformat failure must neither veto a native publication
        // nor return the preceding publication's cached bytes.
        outcome.task.grid.start.tz = Some(fixed(86400, None));
        state.before_publish(&outcome, None).unwrap();
        assert!(cached(&state.configured_report).is_none());
        assert_eq!(state.configured_pdf().unwrap_err().class, "ValueError");
        assert!(cached(&state.configured_report).is_none());
        assert_eq!(cached(&state.hourly_report), Some(&second));

        outcome.task.grid.start = start;
        state.before_publish(&outcome, None).unwrap();
        assert!(state.configured_pdf().unwrap().is_some());
        assert_eq!(state.hourly_pdf().unwrap().unwrap(), second);
    }
}
