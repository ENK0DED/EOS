![AkkudoktorEOS](./docs/_static/logo.png#gh-light-mode-only)
![AkkudoktorEOS](./docs/_static/logo_dark.png#gh-dark-mode-only)

**EOS plans when your battery charges, your car charges and your heat pump runs: based on your
PV forecast, your consumption and the electricity price.** EOS does not switch anything itself. Your
home automation with Home Assistant or Node-RED does that.

> **Deutsch:** EOS plant, wann dein Akku lädt, dein E-Auto lädt und deine Wärmepumpe läuft: nach
> PV-Prognose, Verbrauch und Strompreis. **Neu hier? Starte auf [eos.akkudoktor.net](https://eos.akkudoktor.net/).**
> Nach etwa 30 Minuten siehst du einen Plan für dein Haus, geschaltet wird nichts.

## Wattwerk in this fork

Wattwerk combines the Rust EOS server and [dashboard](web/README.md) in a standalone Linux
container or a local Home Assistant app. The [packaging guide](rust/packaging/README.md)
covers offline builds, a loopback test and installation. Use a separate data
directory while evaluating it. The Python server below remains the reference.
The optional [Home Assistant integration](custom_components/wattwerk) connects
to the server over its HTTP API.

### Home Assistant integration (HACS)

The integration **Wattwerk** (working name) brings the plan, the forecasts and the
daily settings of a running EOS server into Home Assistant as devices, entities and
actions. It works with the add-on and with a server in Docker or on another machine.
It is developed in the fork [ENK0DED/EOS](https://github.com/ENK0DED/EOS); the EOS
server it connects to is the work of
[Akkudoktor-EOS](https://github.com/Akkudoktor-EOS/EOS) and its authors.

1. In Home Assistant, open **HACS**, then the menu (⋮, top right), then
   **Custom repositories**.
2. Enter `https://github.com/ENK0DED/EOS`, the repository that holds the integration,
   choose the type **Integration** and select **Add**.
3. Search for **Wattwerk**, select **Download** and restart Home Assistant.
4. Go to **Settings → Devices & services → Add integration**, choose **Wattwerk** and
   enter the address of the EOS server, for example `http://192.168.1.20:8503`.

See [the integration's README](custom_components/wattwerk/README.md) for its entities,
options and actions.

## Where to go

| You want to | Go to |
| --- | --- |
| Set up and use EOS | [Step-by-step guides](https://eos.akkudoktor.net/anleitungen.html) (German) |
| Ask a question | [Akkudoktor forum: Fragen und Hilfe](https://akkudoktor.net/c/akkudoktor-eos/fragen-und-hilfe/85) |
| Discuss an idea | [Akkudoktor forum: Weiterentwicklung](https://akkudoktor.net/c/akkudoktor-eos/weiterentwicklung/132) |
| Report a bug or request a feature | [Issue tracker](https://github.com/Akkudoktor-EOS/EOS/issues) |
| Upgrade an existing installation | [Upgrade guide](docs/akkudoktoreos/upgrade-ohmrakel42.md), back up first |
| Develop EOS | [Developer documentation](https://akkudoktor-eos.readthedocs.io/) and [contributing guide](CONTRIBUTING.md) |
| Support EOS | [Crowdfunding](https://tools.akkudoktor.net/eos/) |

License: Apache 2.0, see [LICENSE](LICENSE). Changes: [CHANGELOG](CHANGELOG.md).

[![Contributors](https://contrib.rocks/image?repo=Akkudoktor-EOS/EOS)](https://github.com/Akkudoktor-EOS/EOS/graphs/contributors)
