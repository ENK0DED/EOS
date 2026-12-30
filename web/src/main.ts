/** Mount the localized Vue app with routes relative to the ingress root. */
import { Effect } from "effect";
import { createApp } from "vue";
import { createRouter, createWebHashHistory } from "vue-router";
import { createI18n } from "vue-i18n";
import { translations } from "./messages";
import App from "./App.vue";
import Overview from "./components/Overview.vue";
import mark from "./components/wattwerk.svg?inline";
import "./style.css";

const icon = document.createElement("link");
icon.rel = "icon";
icon.href = mark;
document.head.append(icon);

// The gallery replaces the network and the clock of its page, so it starts and ends with a load.
const gallery = location.hash.startsWith("#/gallery");
const devices = () => import("./devices/Devices.vue");
void Effect.runPromise(
  Effect.gen(function* () {
    if (gallery) (yield* Effect.promise(() => import("./gallery/sample"))).install();
    const router = createRouter({
      history: createWebHashHistory(),
      routes: [
        { path: "/", name: "overview", component: Overview },
        {
          path: "/forecast",
          name: "forecast",
          component: () => import("./components/ForecastPage.vue"),
        },
        { path: "/devices", name: "devices", component: devices },
        { path: "/devices/:id", name: "device", component: devices },
        { path: "/models", name: "models", component: () => import("./models/Models.vue") },
        {
          path: "/settings/:section?",
          name: "settings",
          component: () => import("./settings/Settings.vue"),
        },
        { path: "/system", name: "system", component: () => import("./components/System.vue") },
        {
          path: "/gallery",
          name: "gallery",
          component: () => import("./gallery/Gallery.vue"),
        },
        { path: "/:pathMatch(.*)*", redirect: "/" },
      ],
      scrollBehavior: (to, from) => {
        const path = to.query.path;
        const target = typeof path === "string" && document.getElementById("field-" + path);
        if (target) return { el: target, top: 60 };
        // Another chart on the same page stays where it is.
        return to.path === from.path && to.query.metric !== from.query.metric ? false : { top: 0 };
      },
    });
    router.beforeEach((to) => {
      if ((to.name === "gallery") === gallery) return;
      const { href } = router.resolve(to);
      // Unlike an assigned location, this raises no event that runs this guard again.
      if (location.hash !== href) history.pushState(null, "", href);
      location.reload();
      return new Promise<never>(() => {});
    });
    const i18n = createI18n({
      legacy: false,
      locale: navigator.language.startsWith("de") ? "de" : "en",
      fallbackLocale: "en",
      messages: translations,
    });
    const app = createApp(App).use(i18n).use(router);
    yield* Effect.promise(() => router.isReady());
    app.mount("#app");
  }),
);
