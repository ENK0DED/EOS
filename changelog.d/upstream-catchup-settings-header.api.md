**Changes of the settings by several clients in Wattwerk.** Answers with the whole configuration
carry the header `X-Wattwerk-Settings`. A client that sends it back with a change or a save gets 412
if somebody else changed the settings meanwhile. Without the header nothing changes.
