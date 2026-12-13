import { Effect } from "effect";
import { createApp } from "vue";
import { createRouter, createWebHistory, createMemoryHistory } from "vue-router";
import App from "./App.vue";

void Effect.runPromise(
  Effect.gen(function* () {
    const local = !/^https?:$/.test(location.protocol);
    const router = createRouter({
      history: local ? createMemoryHistory() : createWebHistory(location.pathname),
      routes: [{ path: "/", component: App }],
    });
    const app = createApp(App).use(router);
    if (local) yield* Effect.promise(() => router.replace("/" + location.search));
    yield* Effect.promise(() => router.isReady());
    app.mount("#app");
  }),
);
