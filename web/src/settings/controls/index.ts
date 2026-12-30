/** Choose the control for a setting from its catalog entry and its schema. */
import { type Component } from "vue";
import type { Entry } from "../catalog";
import { kindOf, resolve, type SchemaNode } from "../schema";
import ChoiceControl from "./ChoiceControl.vue";
import DurationControl from "./DurationControl.vue";
import JsonControl from "./JsonControl.vue";
import ListControl from "./ListControl.vue";
import MapControl from "./MapControl.vue";
import NumberControl from "./NumberControl.vue";
import ObjectControl from "./ObjectControl.vue";
import SecretControl from "./SecretControl.vue";
import TextControl from "./TextControl.vue";
import ChannelList from "../pickers/ChannelList.vue";
import EntityControl from "../pickers/EntityControl.vue";
import LinkedSettings from "../pickers/LinkedSettings.vue";
import MemberControl from "../pickers/MemberControl.vue";
import MeterKeys from "../pickers/MeterKeys.vue";
import MeterList from "../pickers/MeterList.vue";
import OwnSensors from "../pickers/OwnSensors.vue";
import ProfileControl from "../pickers/ProfileControl.vue";
import SensorChoice from "../pickers/SensorChoice.vue";
import SensorList from "../pickers/SensorList.vue";
import WeatherFallbacks from "../WeatherFallbacks.vue";

/** Controls by the first word of `input` in the catalog. They take the setting's path only. */
const special: Readonly<Record<string, Component>> = {
  channels: ChannelList,
  device: MemberControl,
  entity: EntityControl,
  linked: LinkedSettings,
  measurement: SensorChoice,
  meterkeys: MeterKeys,
  meters: MeterList,
  own: OwnSensors,
  profile: ProfileControl,
  ranking: WeatherFallbacks,
  secret: SecretControl,
  sensors: SensorList,
  zone: MemberControl,
};

/**
 * The control of a setting. One that the catalog does not know, for example of a newer server,
 * still gets the control of its type.
 */
export function controlFor(node: SchemaNode, entry: Entry): Component {
  const [input = "", stored] = entry.input?.split(":") ?? [];
  const known = special[input];
  if (known) return known;
  const kind = kindOf(node);
  switch (kind) {
    case "enum":
    case "boolean":
      return ChoiceControl;
    case "integer":
    case "number":
      if (input === "select" && entry.options) return ChoiceControl;
      return stored ? DurationControl : NumberControl;
    case "string":
      return entry.options && Object.keys(entry.options).length > 0 && input === "select"
        ? ChoiceControl
        : TextControl;
    case "list":
      return kindOf(resolve(node).items ?? {}) === "enum" || input === "multiselect"
        ? ChoiceControl
        : ListControl;
    case "map":
      return MapControl;
    case "object":
      return ObjectControl;
    case "json":
      return JsonControl;
  }
}
