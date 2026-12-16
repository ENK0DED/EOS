<script setup lang="ts">
/** The looks of content.css, which pages share without a component. */
import { bandClass } from "@/devices/modes";

const modes = ["FORCED_CHARGE", "FORCED_DISCHARGE", "SELF_CONSUMPTION", "RUN", "OFF"];
const facts = { Capacity: "10 kWh", Charge: "64 %", "Last change": "12:05" };
const lists = [
  { name: ".facts", look: "grid gap-3" },
  { name: ".facts .rows", look: "rows" },
  { name: ".facts .figures", look: "figures flex flex-wrap gap-x-7 gap-y-3" },
];
</script>

<template>
  <div class="grid items-start gap-6 md:grid-cols-2">
    <div class="panel grid gap-3" data-shared="text">
      <p class="muted"><code>.muted</code> introduces a page or panel, or says that it is empty.</p>
      <p class="hint"><code>.hint</code> explains a control, a value or a chart.</p>
      <p class="problem"><code>.problem</code> says what to correct.</p>
      <p class="status"><code>.status</code> confirms a result.</p>
      <p class="callout"><code>.callout</code> warns inside a panel or dialog.</p>
    </div>
    <div class="panel" data-shared="modes">
      <p class="muted mb-3">
        Device modes, from <code>bandClass()</code>. On the right the steps for the green card.
      </p>
      <div v-for="mode in modes" :key="mode" class="flex items-center gap-3 text-caption">
        <span class="h-5 w-12 rounded-sm" :class="bandClass(mode)" />
        <span class="feature green p-1"
          ><span class="block h-5 w-12 rounded-sm" :class="bandClass(mode)"
        /></span>
        {{ mode }}
      </div>
    </div>
    <div v-for="{ name, look } in lists" :key="name" class="panel" data-shared="facts">
      <p class="muted mb-3">
        <code>{{ name }}</code>
      </p>
      <dl class="facts" :class="look">
        <div v-for="(value, label) in facts" :key="label">
          <dt>{{ label }}</dt>
          <dd>{{ value }}</dd>
        </div>
      </dl>
    </div>
    <div class="panel" data-shared="table">
      <table class="data-table">
        <caption>
          <code>.data-table</code>
          with
          <code>.num</code>
          and the current row
        </caption>
        <thead>
          <tr>
            <th scope="col">Start</th>
            <th scope="col" class="num">Power</th>
          </tr>
        </thead>
        <tbody>
          <tr>
            <th scope="row">12:00</th>
            <td class="num">1.2 kW</td>
          </tr>
          <tr aria-current="true">
            <th scope="row">13:00</th>
            <td class="num">0.4 kW</td>
          </tr>
        </tbody>
      </table>
    </div>
  </div>
</template>

<style scoped>
.green {
  background: var(--feature);
}
</style>
