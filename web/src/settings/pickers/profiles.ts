/** The data files for types of device on the server: those of Wattwerk and the user's own. */
import { inject, provide, type InjectionKey } from "vue";
import type { DeviceProfile } from "@/api";

export type ProfileKind = "battery" | "inverter";
type Read = (kind: ProfileKind) => Promise<readonly DeviceProfile[]>;
const key: InjectionKey<Read> = Symbol("device profiles");
export const provideProfiles = (read: Read) => provide(key, read);
/** Without a server that lists them, only the types of the catalog are known. */
export const useProfiles = (): Read => inject(key, async () => []);
