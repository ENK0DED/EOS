**Entities of Home Assistant.** The new endpoint `GET /v1/homeassistant/home` lists the entities of
Home Assistant with their names, rooms and devices, and the settings of its energy dashboard. The
settings pages can offer them for selection instead of asking for an entity ID. It only reads and
uses the access of the Home Assistant adapter. Positions, access tokens and the zone a person is in
are not passed on.
