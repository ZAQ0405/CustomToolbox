import { createApp } from "vue";
import { createPinia } from "pinia";
import SearchWindow from "./components/SearchWindow.vue";
import "./style.css";

createApp(SearchWindow).use(createPinia()).mount("#app");
