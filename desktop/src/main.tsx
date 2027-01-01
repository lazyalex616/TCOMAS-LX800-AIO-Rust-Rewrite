import { createRoot } from "react-dom/client";
import { MotionConfig } from "motion/react";
import "./style.css";
import App from "./App";
createRoot(document.getElementById("root")!).render(
  <MotionConfig reducedMotion="user">
    <App />
  </MotionConfig>,
);
