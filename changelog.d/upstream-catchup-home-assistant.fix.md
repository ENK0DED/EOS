**Forecast update in the Wattwerk integration of Home Assistant.** If a provider fails, the action
shows the reason given by the server, and the forecasts of the other providers are read again.

The mode sensors of a battery show `pv_charge_limit_w`, the limit for charging from PV, as an
attribute, and all sensors of a device follow the steps of the plan without waiting for a poll.
