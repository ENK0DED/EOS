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
import PeakPowerControl from "./PeakPowerControl.vue";
import SecretControl from "./SecretControl.vue";
import TextControl from "./TextControl.vue";
import ColorControl from "./ColorControl.vue";
import CompassControl from "./CompassControl.vue";
import CurveControl from "./CurveControl.vue";
import FanLevelControl from "./FanLevelControl.vue";
import HorizonControl from "./HorizonControl.vue";
import ImportControl from "./ImportControl.vue";
import LevelsControl from "./LevelsControl.vue";
import LinesControl from "./LinesControl.vue";
import MomentControl from "./MomentControl.vue";
import SectionsControl from "./SectionsControl.vue";
import TiltControl from "./TiltControl.vue";
import TimeWindowsControl from "./TimeWindowsControl.vue";
import UnionControl from "./UnionControl.vue";
import WeekdaysControl from "./WeekdaysControl.vue";
import WeightsControl from "./WeightsControl.vue";
import ChannelList from "../pickers/ChannelList.vue";
import EntityControl from "../pickers/EntityControl.vue";
import LinkedSettings from "../pickers/LinkedSettings.vue";
import MemberControl from "../pickers/MemberControl.vue";
import MeterKeys from "../pickers/MeterKeys.vue";
import MeterList from "../pickers/MeterList.vue";
import OwnSensors from "../pickers/OwnSensors.vue";
import ProfileControl from "../pickers/ProfileControl.vue";
import SensorChoice from "../pickers/SensorChoice.vue";
import SentControl from "../pickers/SentControl.vue";
import SensorList from "../pickers/SensorList.vue";
import WeatherFallbacks from "../WeatherFallbacks.vue";

/** Controls by the first word of `input` in the catalog. They take the setting's path only. */
const special: Readonly<Record<string, Component>> = {
  peakpower: PeakPowerControl,
  ranking: WeatherFallbacks,
  secret: SecretControl,
  timewindows: TimeWindowsControl,
  time: MomentControl,
  date: MomentControl,
  datetime: MomentControl,
  weekdays: WeekdaysControl,
  compass: CompassControl,
  tilt: TiltControl,
  horizon: HorizonControl,
  curve: CurveControl,
  sections: SectionsControl,
  levels: LevelsControl,
  weights: WeightsControl,
  lines: LinesControl,
  color: ColorControl,
  union: UnionControl,
  fanlevel: FanLevelControl,
  import: ImportControl,
  channels: ChannelList,
  device: MemberControl,
  entity: EntityControl,
  linked: LinkedSettings,
  measurement: SensorChoice,
  meterkeys: MeterKeys,
  meters: MeterList,
  own: OwnSensors,
  profile: ProfileControl,
  sensors: SensorList,
  sent: SentControl,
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
      return input === "duration" && stored ? DurationControl : NumberControl;
    case "string":
      return input === "select" &&
        (stored === "zones" || Object.keys(entry.options ?? {}).length > 0)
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
