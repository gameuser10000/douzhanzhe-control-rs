import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./index.css";

// 仅在用户真正用 Tab 键导航时显示焦点框。
// WebView2 打开窗口时会自动聚焦第一个按钮（最小化），否则会残留白框。
window.addEventListener("keydown", (e) => {
  if (e.key === "Tab" && !e.altKey) document.documentElement.dataset.kbdNav = "";
});
window.addEventListener("pointerdown", () => {
  delete document.documentElement.dataset.kbdNav;
});

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>
);
