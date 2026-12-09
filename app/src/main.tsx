import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import Overlay from "./Overlay";
import Home from "./Home";
import "./styles.css";

// One web bundle serves both windows; the window's label decides which screen it shows.
const label = getCurrentWindow().label;
document.body.dataset.window = label;

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>{label === "overlay" ? <Overlay /> : <Home />}</React.StrictMode>,
);
