//! Single-page PDF of `server/rest/optimizereport.py:optimization_report`.
use eos_optimization::{Result, solution::PlanningOutcome};

pub(crate) fn optimization_report(outcome: &PlanningOutcome<'_>, hourly: bool) -> Result<Vec<u8>> {
    let result = &outcome.result;
    let grid = &outcome.task.grid;
    let mut lines = vec![
        "EOS optimization report (OHMRAKEL42)".to_owned(),
        format!("Start: {}", grid.start.isoformat('T')?),
        format!("Slot duration: {} seconds", grid.interval_seconds),
        format!("Simulated slots: {}", outcome.task.problem.slots()),
        format!(
            "Grid import: {:.3} kWh",
            result.grid_import_wh.iter().sum::<f64>() / 1000.0
        ),
        format!(
            "Grid export: {:.3} kWh",
            result.grid_export_wh.iter().sum::<f64>() / 1000.0
        ),
        format!("Costs: {:.4} EUR", result.total_cost_eur),
        format!("Feed-in revenue: {:.4} EUR", result.total_revenue_eur),
        format!("Losses: {:.1} Wh", result.total_losses_wh),
        format!("Objective: {:.4} EUR", outcome.breakdown.total_eur),
        String::new(),
        "This report endpoint is deprecated.".to_owned(),
    ];
    let footer = if hourly {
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
