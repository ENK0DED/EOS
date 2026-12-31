<script setup lang="ts">
/** Buttons, badges, dialogs and form controls. */
import { ref, shallowRef } from "vue";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  Alert02Icon,
  Cancel01Icon,
  LoaderCircleIcon,
  RefreshCwIcon,
  RotateCcwIcon,
  Settings01Icon,
  Tick02Icon,
} from "@hugeicons/core-free-icons";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "@ui-sdk/vue/collapsible";
import { Field, FieldDescription, FieldError, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import { Select } from "@ui-sdk/vue/select";
import { Switch, SwitchThumb } from "@ui-sdk/vue/switch";
import { Textarea } from "@ui-sdk/vue/textarea";
import uses from "virtual:uses";
import Brand from "@/components/Brand.vue";
import CheckBox from "@/components/CheckBox.vue";
import Choices from "@/components/Choices.vue";
import ConfirmDialog from "@/components/ConfirmDialog.vue";
import IconButton from "@/components/IconButton.vue";
import SearchInput from "@/components/SearchInput.vue";
import SelectOptions from "@/components/SelectOptions.vue";
import { Badge, type BadgeVariants } from "@/components/ui/badge";
import { Button, type ButtonVariants } from "@/components/ui/button";
import {
  Dialog,
  DialogBody,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Message, type MessageTone } from "@/components/ui/message";
import { toast } from "@/components/ui/toast";
import Specimen from "./Specimen.vue";

const names = <T extends string>(all: Record<T, true>) => Object.keys(all) as T[];
// Typed as complete, so a new variant cannot be missing here.
const buttonVariants = names<NonNullable<ButtonVariants["variant"]>>({
  default: true,
  secondary: true,
  ghost: true,
  text: true,
  destructive: true,
});
const buttonSizes = names<NonNullable<ButtonVariants["size"]>>({
  default: true,
  sm: true,
  "icon-sm": true,
  icon: true,
});
const messages: { tone: MessageTone; text: string; action?: string }[] = [
  { tone: "info", text: "Choose your data sources to get a first plan." },
  { tone: "success", text: "Your home is set up." },
  { tone: "warning", text: "The prices are from yesterday.", action: "Try again" },
  { tone: "error", text: "The optimizer found no plan.", action: "Try again" },
];
const badgeVariants = names<NonNullable<BadgeVariants["variant"]>>({
  neutral: true,
  secondary: true,
  info: true,
  success: true,
  warning: true,
  error: true,
  count: true,
});

/** How often the pages use a look. */
function count(tag: string, look: Record<string, string>) {
  // An IconButton is a Button with another preset.
  const presets: Record<string, Record<string, string>> = {
    [tag]: { variant: "default", size: "default" },
    ...(tag === "Button" && { IconButton: { variant: "ghost", size: "icon" } }),
  };
  const found = uses.filter(
    (use) =>
      presets[use.tag] &&
      Object.entries(look).every(([name, value]) =>
        (use.looks[name as "variant" | "size"] ?? [presets[use.tag]![name]]).includes(value),
      ),
  );
  return found.length ? `${found.length}×` : "unused";
}

const dialog = shallowRef(false);
const wide = shallowRef(false);
const text = ref("12.5");
const query = shallowRef("");
const choice = shallowRef("Power");
const on = shallowRef(true);
const off = shallowRef(false);
const options = [
  { value: "a", label: "Self-consumption" },
  { value: "b", label: "Charge from grid", changed: true },
  { value: "c", label: "Off" },
];
const selected = shallowRef("a");
</script>

<template>
  <Specimen component="Button" title="every variant and size, with the number of uses" panel>
    <!-- Positioned, so that the hidden text of the buttons scrolls along. -->
    <div class="relative overflow-x-auto">
      <table class="text-left text-sm">
        <thead class="text-on-surface-variant">
          <tr>
            <th scope="col" />
            <th v-for="size in buttonSizes" :key="size" scope="col" class="px-2 font-medium">
              {{ size }}
            </th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="variant in buttonVariants" :key="variant">
            <th scope="row" class="pr-3 font-medium text-on-surface-variant">{{ variant }}</th>
            <td v-for="size in buttonSizes" :key="size" class="p-2 align-bottom">
              <Button
                :variant="variant"
                :size="size"
                :aria-label="size.startsWith('icon') ? variant + ' ' + size : undefined"
              >
                <HugeiconsIcon
                  :icon="RefreshCwIcon"
                  :stroke-width="2"
                  aria-hidden="true"
                /><template v-if="!size.startsWith('icon')">Refresh</template>
              </Button>
              <span class="block text-on-surface-variant">{{
                count("Button", { variant, size })
              }}</span>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
  </Specimen>

  <Specimen component="Button" title="states" panel>
    <div class="flex flex-wrap items-center gap-3">
      <template v-for="variant in buttonVariants" :key="variant">
        <Button :variant="variant">
          <HugeiconsIcon
            :icon="RefreshCwIcon"
            :stroke-width="2"
            aria-hidden="true"
            data-icon="inline-start"
          />Icon first
        </Button>
        <Button :variant="variant" disabled
          ><HugeiconsIcon
            :icon="Settings01Icon"
            :stroke-width="2"
            aria-hidden="true"
          />Disabled</Button
        >
      </template>
      <Button variant="secondary">
        Icon last<HugeiconsIcon
          :icon="RefreshCwIcon"
          :stroke-width="2"
          aria-hidden="true"
          data-icon="inline-end"
        />
      </Button>
      <Button variant="secondary">
        <HugeiconsIcon
          :icon="RefreshCwIcon"
          :stroke-width="2"
          aria-hidden="true"
          class="animate-spin"
        />Busy
      </Button>
      <Button variant="secondary" aria-expanded="true"
        ><HugeiconsIcon
          :icon="Settings01Icon"
          :stroke-width="2"
          aria-hidden="true"
        />Expanded</Button
      >
      <Button as-child variant="secondary"
        ><RouterLink to="/system"
          ><HugeiconsIcon
            :icon="Settings01Icon"
            :stroke-width="2"
            aria-hidden="true"
          />Link</RouterLink
        ></Button
      >
    </div>
  </Specimen>

  <Specimen component="Message" title="for the whole page">
    <Message v-for="{ tone, text, action } in messages" :key="tone" :tone="tone" page
      >{{ text
      }}<template v-if="action" #actions
        ><Button variant="secondary"
          ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true" />{{
            action
          }}</Button
        ></template
      ></Message
    >
  </Specimen>
  <Specimen component="Message" title="inside a panel or dialog" panel>
    <div class="grid gap-3">
      <Message v-for="{ tone, text, action } in messages" :key="tone" :tone="tone"
        >{{ text
        }}<template v-if="action" #actions
          ><Button variant="secondary" size="sm"
            ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true" />{{
              action
            }}</Button
          ></template
        ></Message
      >
      <Message busy :icon="LoaderCircleIcon">Planning… This can take a few minutes.</Message>
    </div>
  </Specimen>
  <Specimen component="Badge" title="every variant, with the number of uses" panel>
    <div class="flex flex-wrap gap-x-5 gap-y-3">
      <div v-for="variant in badgeVariants" :key="variant" class="grid justify-items-start gap-1">
        <Badge :variant="variant">{{ variant === "count" ? 3 : variant }}</Badge>
        <Badge v-if="variant !== 'count'" :variant="variant">
          <HugeiconsIcon :icon="Alert02Icon" :stroke-width="2" aria-hidden="true" />{{ variant }}
        </Badge>
        <span class="text-sm text-on-surface-variant">{{ count("Badge", { variant }) }}</span>
      </div>
    </div>
    <p class="mt-3 text-sm text-on-surface-variant">
      ModelPanel and WeatherForecast also pick a variant from the model state. These uses are not in
      the numbers.
    </p>
  </Specimen>

  <div class="grid gap-6 md:grid-cols-2">
    <Specimen component="Dialog" title="opens on click" panel>
      <div class="flex flex-wrap gap-3">
        <Button variant="secondary" @click="dialog = true"
          ><HugeiconsIcon
            :icon="Settings01Icon"
            :stroke-width="2"
            aria-hidden="true"
          />Plain</Button
        >
        <Button variant="secondary" @click="wide = true"
          ><HugeiconsIcon :icon="Settings01Icon" :stroke-width="2" aria-hidden="true" />Wide, with
          footer</Button
        >
      </div>
    </Specimen>
    <Specimen component="ConfirmDialog" title="opens on click" panel>
      <div class="flex flex-wrap gap-3">
        <ConfirmDialog
          title="Retrain Adaptive PV?"
          description="Fit this model again using the measurements on this server."
          confirm-label="Retrain"
          :icon="RefreshCwIcon"
        >
          <template #trigger
            ><HugeiconsIcon
              :icon="RefreshCwIcon"
              :stroke-width="2"
              aria-hidden="true"
            />Default</template
          >
        </ConfirmDialog>
        <ConfirmDialog
          title="Reset Adaptive PV?"
          description="Clear the saved fit and keep the measurements."
          confirm-label="Reset"
          :icon="RotateCcwIcon"
          danger
        >
          <template #trigger
            ><HugeiconsIcon
              :icon="RotateCcwIcon"
              :stroke-width="2"
              aria-hidden="true"
            />Danger</template
          >
        </ConfirmDialog>
        <ConfirmDialog title="" description="" confirm-label="Reset" :icon="RotateCcwIcon" disabled>
          <template #trigger
            ><HugeiconsIcon
              :icon="RotateCcwIcon"
              :stroke-width="2"
              aria-hidden="true"
            />Disabled</template
          >
        </ConfirmDialog>
      </div>
    </Specimen>
    <Specimen component="IconButton" title="its name shows under the mouse and on focus" panel>
      <div class="flex flex-wrap gap-3">
        <IconButton label="Refresh"
          ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true"
        /></IconButton>
        <IconButton label="Refresh" variant="secondary"
          ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true"
        /></IconButton>
        <IconButton label="Refresh" size="icon-sm"
          ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true"
        /></IconButton>
      </div>
    </Specimen>
    <Specimen component="ToastHost" title="opens on click, at the bottom of the window" panel>
      <Button variant="secondary" @click="toast('The plan is ready')"
        ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />Show a
        result</Button
      >
    </Specimen>
    <Specimen component="Choices" panel>
      <Choices v-model="choice" label="Metric" :options="['Power', 'Prices', 'Charge']" />
    </Specimen>
    <Specimen component="Brand" panel><Brand /></Specimen>
    <Specimen component="CheckBox" title="on, off, disabled, with .choice label" panel>
      <div class="flex flex-wrap gap-5">
        <label class="choice"><CheckBox v-model:checked="on" />Living room</label>
        <label class="choice"><CheckBox v-model:checked="off" />Bedroom</label>
        <label class="choice"><CheckBox :checked="true" disabled />Disabled</label>
      </div>
    </Specimen>
    <Specimen component="Switch" title="on, off, disabled, with .choice label" panel>
      <div class="flex flex-wrap gap-5">
        <label class="choice"
          ><Switch v-model:checked="on"><SwitchThumb /></Switch>Charge</label
        >
        <label class="choice"
          ><Switch v-model:checked="off"><SwitchThumb /></Switch>Plugged in</label
        >
        <label class="choice"
          ><Switch disabled><SwitchThumb /></Switch>Disabled</label
        >
      </div>
    </Specimen>
    <Specimen component="SelectOptions" title="inside Select" panel>
      <div class="grid gap-3" data-source="select">
        <Select v-model="selected"><SelectOptions :options="options" label="Mode" /></Select>
        <Select default-value="a" disabled
          ><SelectOptions :options="options" label="Disabled mode"
        /></Select>
      </div>
    </Specimen>
    <Specimen component="Collapsible" title="with a link button" panel>
      <Collapsible>
        <CollapsibleTrigger
          ><template #render="{ props: trigger }"
            ><Button variant="text" size="sm" v-bind="trigger"
              ><HugeiconsIcon :icon="Settings01Icon" :stroke-width="2" aria-hidden="true" />More
              settings</Button
            ></template
          ></CollapsibleTrigger
        >
        <CollapsiblePanel>Settings</CollapsiblePanel>
      </Collapsible>
    </Specimen>
  </div>

  <Specimen component="Input" title="in a Field of a device form" panel>
    <div data-form data-source="form">
      <div class="fields">
        <Field>
          <FieldLabel>Value</FieldLabel>
          <Input v-model="text" inputmode="decimal" placeholder=" " />
          <FieldDescription>Between 0 and 100 %.</FieldDescription>
        </Field>
        <Field>
          <FieldLabel>Empty</FieldLabel>
          <Input placeholder="Placeholder" />
        </Field>
        <Field invalid>
          <FieldLabel>Invalid</FieldLabel>
          <Input default-value="140" placeholder=" " />
          <FieldError match>Enter at most 100.</FieldError>
        </Field>
        <Field disabled>
          <FieldLabel>Disabled</FieldLabel>
          <Input default-value="64" />
        </Field>
        <Field>
          <FieldLabel>Date and time</FieldLabel>
          <Input type="datetime-local" default-value="2026-09-16T12:20" />
        </Field>
        <Field>
          <FieldLabel>Search</FieldLabel>
          <SearchInput v-model="query" placeholder="Contains" />
        </Field>
        <Field>
          <FieldLabel>JSON</FieldLabel>
          <Textarea class="control" default-value="[1, 2]" placeholder=" " rows="2" />
        </Field>
      </div>
      <p class="status">Saved for 12:20.</p>
    </div>
  </Specimen>

  <Dialog v-model:open="dialog">
    <DialogContent>
      <DialogHeader>
        <DialogTitle>Plain dialog</DialogTitle>
        <DialogDescription>The About dialog looks like this.</DialogDescription>
      </DialogHeader>
    </DialogContent>
  </Dialog>
  <Dialog v-model:open="wide">
    <DialogContent data-form class="sm:max-w-xl">
      <DialogHeader>
        <DialogTitle>Wide dialog</DialogTitle>
        <DialogDescription>Planning uses this width and footer.</DialogDescription>
      </DialogHeader>
      <DialogBody>
        <p v-for="n in 20" :key="n">Only this part scrolls, line {{ n }}.</p>
      </DialogBody>
      <DialogFooter>
        <Button variant="text" @click="wide = false"
          ><HugeiconsIcon :icon="Cancel01Icon" :stroke-width="2" aria-hidden="true" />Cancel</Button
        >
        <Button @click="wide = false"
          ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />Close</Button
        >
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
