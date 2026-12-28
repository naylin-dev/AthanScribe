import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import "./styles.css";
import { initialTheme, THEME_STORAGE_KEY } from "./theme";

let storedTheme: string | null = null;
try {
  storedTheme = window.localStorage.getItem(THEME_STORAGE_KEY);
} catch {
  // Storage can be unavailable; fall back to the OS preference.
}
const prefersLight = window.matchMedia?.("(prefers-color-scheme: light)").matches ?? false;
document.documentElement.dataset.theme = initialTheme(storedTheme, prefersLight);

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
