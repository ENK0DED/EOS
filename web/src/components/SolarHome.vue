<script setup lang="ts">
defineProps<{ solar: boolean; vehicle: boolean }>();
</script>
<template>
  <svg viewBox="0 0 400 320" aria-hidden="true" class="villa">
    <defs>
      <linearGradient id="glass" x2=".8" y2="1">
        <stop stop-color="#213550" />
        <stop offset="1" stop-color="#7090a9" />
      </linearGradient>
      <linearGradient id="side" x2="1" y2=".3">
        <stop stop-color="#96acc6" />
        <stop offset="1" stop-color="#d0dfeb" />
      </linearGradient>
      <linearGradient id="front" x2="0" y2="1">
        <stop stop-color="#d1dfec" />
        <stop offset=".36" stop-color="white" />
        <stop offset="1" stop-color="#edf4fa" />
      </linearGradient>
      <linearGradient id="roof" x2="1" y2="1">
        <stop stop-color="#435877" />
        <stop offset="1" stop-color="#1b2c47" />
      </linearGradient>
      <linearGradient id="leaf" x2="1" y2=".5">
        <stop stop-color="#add3a4" />
        <stop offset=".52" stop-color="#65af92" />
        <stop offset="1" stop-color="#358377" />
      </linearGradient>
      <linearGradient id="cell" x2=".7" y2="1">
        <stop stop-color="#497cd8" />
        <stop offset=".65" stop-color="#1b4287" />
        <stop offset="1" stop-color="#152e6e" />
      </linearGradient>
      <pattern id="cells" width="21" height="27" patternUnits="userSpaceOnUse">
        <rect width="21" height="27" fill="url(#cell)" stroke="#d3e6fc" stroke-width="1.3" />
        <path d="M7 0v27M14 0v27M0 9h21M0 18h21" stroke="#a8d1ff" stroke-width=".4" opacity=".8" />
      </pattern>
      <pattern id="cedar" width="4" height="5" patternUnits="userSpaceOnUse">
        <rect width="4" height="5" fill="#db9f6c" />
        <path d="M0 0v5" stroke="#a46d4a" stroke-width="1.5" />
      </pattern>
      <g id="tree">
        <ellipse rx="23" ry="7" fill="#2f635e" opacity=".2" />
        <rect x="-2.5" y="-56" width="5" height="56" fill="#876d5c" />
        <path
          d="M0-102C-14-102-24-62-23-44C-22-12 22-13 22-46C22-62 14-102 0-102"
          fill="url(#leaf)"
        />
        <path
          d="M0-6V-80M0-50L11-65M0-39L-12-55"
          stroke="#316956"
          opacity=".55"
          fill="none"
          stroke-width="2"
        />
      </g>
      <g id="bush">
        <ellipse cy="2" rx="14" ry="5" opacity=".18" />
        <circle cy="-7" r="11" fill="url(#leaf)" />
      </g>
      <g id="window">
        <rect width="48" height="35" rx="1" fill="#a2b3c3" />
        <rect
          x="2"
          y="1"
          width="46"
          height="33"
          fill="url(#glass)"
          stroke="#293d53"
          stroke-width="2"
        />
        <path d="M5 31L24 2H36L17 31" fill="#fff" opacity=".09" />
        <path d="M25 0v34" stroke="#263952" stroke-width="2.5" />
        <path d="M-2 35h53" stroke="#fff" stroke-width="3" />
      </g>
    </defs>
    <path
      d="M17 211L202 306L397 211L218 137Z"
      fill="#396790"
      opacity=".11"
      style="filter: blur(7px)"
    />
    <path d="M16 202v8l183 86 187-86v-8" fill="#abc0cc" />
    <path d="M16 202l183 86 187-86-181-80Z" fill="#daebe0" />
    <path d="M37 200L201 275L370 199L209 130Z" fill="#e1e9ed" />
    <path d="M78 198L213 263L352 201L224 137Z" fill="#92aac3" opacity=".6" />
    <use href="#tree" transform="translate(331 170) scale(.93)" />
    <use href="#tree" transform="translate(355 187) scale(.62)" />
    <path d="M78 114L144 84L211 170V256L78 199Z" fill="url(#front)" />
    <path d="M211 170L326 119V205L211 256Z" fill="url(#side)" />
    <path d="M211 170L326 119V138L211 181Z" fill="#627c9a" opacity=".4" />
    <g transform="matrix(1 .4286 0 1 78 114)">
      <rect x="14" y="33" width="105" height="51" fill="url(#cedar)" />
      <rect x="24" y="38" width="27" height="46" fill="#344861" />
      <rect x="28" y="40" width="19" height="44" fill="#405673" />
      <path d="M43 56v14" stroke="#d8e6f4" stroke-width="2" />
      <use href="#window" transform="translate(58 38) scale(1.13 1.31)" />
      <use href="#window" transform="translate(45 -13) scale(.92 1.09)" />
      <rect y="27" width="133" height="6" fill="#f3f8ff" />
      <path d="M0 33h133v6L0 36Z" fill="#1e374e" opacity=".23" />
      <path d="M0 28H133" stroke="#8da7bd" stroke-width="2" />
    </g>
    <g transform="matrix(1 -.443 0 1 211 170)">
      <use href="#window" transform="translate(10 8) scale(.81 .78)" />
      <use href="#window" transform="translate(58 8) scale(.99 .78)" />
      <use href="#window" transform="translate(10 45) scale(.8 1.15)" />
      <path d="M0 28H115" stroke="#748fab" stroke-width="2" />
    </g>
    <path d="M63 113L144 76L263 24L181 59Z" fill="#728499" />
    <path d="M144 76L263 24L341 119L216 174Z" fill="url(#roof)" />
    <path d="M63 113L144 76L216 174L341 119V126L214 182L143 88L63 121Z" fill="#1b304d" />
    <path d="M64 113L144 76L216 174" fill="none" stroke="#526982" stroke-width="3" />
    <g v-if="solar" transform="matrix(1 -.441 .72 .94 159 80)">
      <rect y="3" width="105" height="81" fill="#0c1a32" />
      <rect width="105" height="81" fill="url(#cells)" stroke="#e1edfc" stroke-width="1.5" />
      <path d="M0 0H43L2 81H0ZM64 0H79L37 81H23Z" opacity=".13" fill="#dcf4ff" />
    </g>
    <path d="M236 201v52l43 19v-52Z" fill="#f7fcff" />
    <path d="M279 220v52l82-37v-50Z" fill="#b9cddd" />
    <path d="M287 225v43l67-30v-43Z" fill="#334963" />
    <path
      v-for="i in 8"
      :key="i"
      :d="'M289 ' + (225 + i * 4.5) + 'l63-28'"
      stroke="#62778c"
      stroke-width="1.4"
    />
    <path d="M232 198l47 20 86-38-48-20Z" fill="#f6fbff" />
    <path d="M241 198l38 16 77-34-39-16Z" fill="#a4b9ce" />
    <path d="M232 198v7l47 21 86-39v-7l-86 38Z" fill="#31465f" />
    <g v-if="vehicle" transform="matrix(1 .43 0 1 246 213)">
      <rect width="23" height="34" rx="3" fill="#bbc9d8" />
      <rect x="-3" y="1" width="23" height="34" rx="3" fill="white" stroke="#c7d7e5" />
      <rect x="3" y="7" width="10" height="2.5" rx="1" fill="#18bc8b" />
    </g>
    <path d="M94 205l29 13-38 17-28-13Z" fill="#b4c6d3" />
    <path d="M85 210l29 13m-39-8 29 13m-39-8 29 13" stroke="white" stroke-width="2" />
    <use href="#tree" transform="translate(53 195) scale(.91)" />
    <use href="#bush" transform="translate(67 204)" />
    <use href="#bush" transform="translate(41 203) scale(.75)" />
    <use href="#bush" transform="translate(184 254)" />
    <use href="#bush" transform="translate(166 248) scale(1.2)" />
    <use href="#bush" transform="translate(148 240) scale(.8)" />
    <use href="#bush" transform="translate(219 266) scale(.74)" />
  </svg>
</template>
