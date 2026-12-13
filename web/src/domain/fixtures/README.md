Answers of the Python reference server, byte for byte, from `parity/rest/golden/` on the
branch `integ/all` (decompressed bodies of the recorded exchanges):

- `configured/`: `e/configured.json`, exchanges 0 (config), 7 (plan), 8 (solution),
  9 (OHMRAKEL42 report), 13 (thermal plan), 15 (status 404 of bat1). Two batteries, a vehicle,
  two inverters, a dishwasher, 15-minute slots, Europe/Berlin.
- `run/`: `e/run.json`, exchanges 0, 2, 3, 4. One battery, hourly slots.
- `status-power.json`: `d/measurement_reads.json` exchange 31 (PowerMeasurement, -300 W).
- `measurement-series.json`: `d/measurement_reads.json` exchange 4 (series with a null).
- `prediction-series.json`: `d/prediction_reads.json` exchange 4.

The recordings run at `2026-09-16T08:20:30.123456Z`.
