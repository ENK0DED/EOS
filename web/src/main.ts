/** Mount the localized Vue app with routes relative to the ingress root. */
import { Effect } from "effect";
import { createApp } from "vue";
import { createRouter, createWebHashHistory } from "vue-router";
import { createI18n } from "vue-i18n";
import { translations } from "./messages";
import App from "./App.vue";
import Overview from "./components/Overview.vue";
import "./style.css";

const devices = () => import("./devices/Devices.vue");
void Effect.runPromise(
  Effect.gen(function* () {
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
        { path: "/:pathMatch(.*)*", redirect: "/" },
      ],
      scrollBehavior: (to) => {
        const path = to.query.path;
        const target = typeof path === "string" && document.getElementById("field-" + path);
        return target ? { el: target, top: 60 } : { top: 0 };
      },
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
