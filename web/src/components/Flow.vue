<script setup lang="ts">
import { BatteryCharging, House, Sun, UtilityPole } from "@lucide/vue";
import { current, battery, exporting } from "../plan";
import { useMediaQuery } from "@vueuse/core";
import SolarHome from "./SolarHome.vue";
const narrow = useMediaQuery("(max-width: 480px)");
</script>
<template>
  <section class="panel flow">
    <div class="line">
      <h2>Energy flow</h2>
      <span class="flow-note"><i />Solar surplus</span>
    </div>
    <div class="scene">
      <SolarHome />
      <svg class="paths" viewBox="0 0 600 300" preserveAspectRatio="none" aria-hidden="true">
        <g
          v-for="(path, key) in narrow
            ? {
                sun: 'M122 39H200Q210 39 218 49L294 111H320',
                home: 'M378 154L426 55Q434 39 453 39H505',
                storage: 'M353 213L405 257Q411 261 422 261H506',
                'grid-power': 'M223 201L181 249Q171 261 155 261H92',
              }
            : {
                sun: 'M85 66H211Q223 66 231 75L266 110H310',
                home: 'M358 158H378Q393 158 401 143L443 77Q451 66 466 66H528',
                storage: 'M344 217L365 236H528',
                'grid-power': 'M240 201L218 224Q208 236 191 236H82',
              }"
          :key="key"
          :class="key"
        >
          <path :d="path" stroke="white" stroke-width="5" />
          <path :d="path" stroke="currentColor" stroke-width="2.5" />
          <path class="pulse" :d="path" stroke="white" stroke-width="2.5" stroke-dasharray="4 28" />
        </g>
      </svg>
      <div class="reading sun">
        <Sun />Solar <b>{{ current.pv.toFixed(2) }} <small>kW</small></b>
      </div>
      <div class="reading home">
        <House />Home <b>{{ current.load.toFixed(2) }} <small>kW</small></b>
      </div>
      <div class="reading grid-power">
        <UtilityPole />To grid <b>{{ exporting.toFixed(2) }} <small>kW</small></b>
      </div>
      <div class="reading storage">
        <BatteryCharging />Battery <b>{{ battery.kw.toFixed(2) }} <small>kW</small></b>
      </div>
    </div>
    <div class="battery">
      <BatteryCharging />Battery charging
      <div><i :style="{ width: battery.percent + '%' }" /></div>
      <strong>{{ battery.percent }}%</strong>
    </div>
  </section>
</template>
<style scoped>
.flow {
  display: flex;
  flex-direction: column;
  overflow: hidden;
  background: radial-gradient(ellipse at 50% 56%, var(--muted), transparent 74%), var(--card);
}
.flow-note,
.battery {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
  font-weight: 600;
}
.flow-note {
  color: var(--good);
}
.flow-note i {
  width: 7px;
  height: 7px;
  background: currentColor;
  border-radius: 50%;
}
.scene {
  position: relative;
  flex: 1;
  min-height: 294px;
  margin: 0 -4px;
  isolation: isolate;
}
.scene:before {
  content: "";
  position: absolute;
  inset: 0;
  background: radial-gradient(var(--border) 0.9px, transparent 1px) center/16px 16px;
  mask-image: radial-gradient(ellipse, #000 30%, transparent 79%);
  z-index: -1;
}
.villa {
  position: absolute;
  width: 60%;
  height: 100%;
  left: 20%;
  filter: drop-shadow(0 10px 10px #192e5517);
}
.paths {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  fill: none;
  stroke-linecap: round;
}
.pulse {
  animation: move 2s linear infinite;
}
@keyframes move {
  to {
    stroke-dashoffset: -32;
  }
}
.sun {
  --tone: var(--sun);
}
.home {
  --tone: var(--usage);
}
.storage {
  --tone: var(--good);
}
.grid-power {
  --tone: var(--tariff);
}
.paths g {
  color: var(--tone);
}
.reading {
  position: absolute;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  font-size: 13px;
  font-weight: 550;
  gap: 5px;
  color: var(--quiet);
  width: 117px;
  padding: 11px 13px;
  background: var(--card);
  box-shadow: 0 4px 14px #14305b0a;
  border: 1px solid var(--border);
  border-radius: 14px;
  transform: translateY(-50%);
}
.reading svg {
  width: 18px;
  height: 18px;
  color: var(--tone);
}
.reading b {
  width: 100%;
  font-size: 22px;
  letter-spacing: -0.04em;
  color: var(--foreground);
  line-height: 1.15;
}
.reading small {
  font-size: 13px;
  font-weight: 500;
  letter-spacing: 0;
}
.reading.sun,
.reading.home {
  top: 22%;
}
.reading.grid-power,
.reading.storage {
  top: 79%;
}
.reading.home,
.reading.storage {
  right: 0;
}
.battery {
  border-top: 1px solid var(--border);
  padding-top: 17px;
  gap: 12px;
}
.battery svg {
  color: var(--good);
  width: 21px;
}
.battery div {
  flex: 1;
  border-radius: 5px;
  background: var(--muted);
  height: 7px;
}
.battery div i {
  display: block;
  background: var(--charge);
  height: 100%;
  border-radius: inherit;
}
@media (max-width: 570px), (min-width: 901px) and (max-width: 1020px) {
  .reading {
    width: 90px;
    padding: 8px;
    font-size: 12px;
    line-height: 1.25;
  }
  .reading svg {
    width: 15px;
  }
  .reading b {
    font-size: 18px;
  }
  .reading small {
    font-size: 11px;
  }
}
@media (max-width: 480px) {
  .scene {
    min-height: 288px;
  }
  .villa {
    left: 10%;
    width: 80%;
  }
  .reading.sun,
  .reading.home {
    top: 13%;
  }
  .reading.grid-power,
  .reading.storage {
    top: 87%;
  }
  .reading {
    background: var(--card);
  }
}
</style>
