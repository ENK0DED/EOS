# Wattwerk

Open **Web UI** to use Wattwerk through Home Assistant ingress. In Settings,
choose providers and save the configuration. Use imported data or local
providers for offline operation. External forecast providers and configured
adapters can make outbound requests.

Wattwerk uses its own app storage. During pre-production, a new build can
require fresh storage. Back up the app before replacing it. Keep
the upstream EOS instance and its databases separate. Avoid enabling two
controllers or measurement senders for the same device.

The optional Wattwerk custom integration connects to the API directly at
`http://local-wattwerk:8503` for a local app. Use the app hostname shown in
Home Assistant if it differs. No host port is needed. A published port gives
direct access to the dashboard and writable API without ingress authentication.
Keep this service on a trusted network.

Based on Akkudoktor-EOS and its contributors. The image includes LICENSE,
NOTICE and dependency notices under `/opt/wattwerk/licenses`. Solar data
comes from the SAM CEC libraries, EMHASS custom definitions and pvlib
(see `/opt/wattwerk/solar/LICENSE-pvlib`).
