//! Quality checks for a chronological five-minute observation window.
use eos_thermal::{
    thermallearning::{ADMISSION_ERROR, Comparison, compare_room_model},
    thermalmodels::RoomModel,
};
use eos_time::datetime::DateTime;

#[derive(Default)]
pub(super) struct Window {
    pub binding: Option<(String, [String; 3])>,
    pub times: Vec<DateTime>,
    pub indoor: Vec<Option<f64>>,
    pub outdoor: Vec<Option<f64>>,
    pub power: Vec<Option<f64>>,
}

#[derive(Default)]
pub(super) struct Assessment {
    pub negative: usize,
    pub usable: usize,
    pub span: Option<(usize, usize)>,
    pub scores: Option<Comparison>,
    pub reason: Option<String>,
}

impl Window {
    pub fn assess(&self, configured: Option<&RoomModel>) -> Assessment {
        let mut result = Assessment::default();
        if let Err(reason) = self.compare(configured, &mut result) {
            result.reason = Some(reason);
        }
        result
    }

    fn compare(
        &self,
        configured: Option<&RoomModel>,
        result: &mut Assessment,
    ) -> Result<(), String> {
        if [self.indoor.len(), self.outdoor.len(), self.power.len()]
            .iter()
            .any(|&n| n != self.times.len())
        {
            return Err("Measurement grids do not align.".into());
        }
        result.negative = self.power.iter().flatten().filter(|n| **n < 0.).count();
        let power: Vec<_> = self
            .power
            .iter()
            .map(|sample| sample.filter(|p| *p >= 0.))
            .collect();
        let mut previous = None;
        let mut first = 0;
        for (i, heat) in power.iter().enumerate() {
            if self.indoor[i].is_none() || self.outdoor[i].is_none() || heat.is_none() {
                continue;
            }
            result.usable += 1;
            // Keep the most recent segment after a gap longer than an hour.
            if previous.is_none_or(|last| i - last > 12) {
                first = i;
            }
            previous = Some(i);
        }
        let last = previous
            .ok_or("No aligned room, outdoor and delivered heat measurements in seven days.")?;
        result.span = Some((first, last));
        let span = first..=last;
        let mut scores = compare_room_model(
            &self.times[span.clone()],
            &self.indoor[span.clone()],
            &self.outdoor[span.clone()],
            &power[span],
            configured,
        )
        .map_err(|e| e.to_string())?;
        if scores.model.is_none() {
            result.reason = Some(ADMISSION_ERROR.into());
        } else if scores.at_bound {
            scores.model = None;
            result.reason =
                Some("Estimate reached a fitting limit. Collect more varied heating data.".into());
        }
        result.scores = Some(scores);
        Ok(())
    }
}

#[test]
fn negative_heat_and_long_gaps_do_not_extend_the_fit() {
    let mut window = Window {
        times: (0..15)
            .map(|i| super::utc(i * super::STEP).unwrap())
            .collect(),
        indoor: vec![Some(20.); 15],
        outdoor: vec![Some(10.); 15],
        power: vec![None; 15],
        ..Window::default()
    };
    window.power[0] = Some(10.);
    window.power[7] = Some(-100.);
    window.power[14] = Some(15.);
    let result = window.assess(None);
    assert_eq!(result.negative, 1);
    assert_eq!(result.usable, 2);
    assert_eq!(result.span, Some((14, 14)));
    assert!(result.reason.is_some());
    assert!(result.scores.is_none());
}
