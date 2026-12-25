import { createRoot } from "react-dom/client";
import { platformName } from "#platform";
import { App } from "./app.ts";
import { actLikeAnApp, browser } from "./browser.ts";
import { native } from "./native.ts";
import "./styles.css";
import { Window } from "./ui/Window.tsx";

document.documentElement.dataset.platform = platformName;
actLikeAnApp();

const app = new App(native, browser);
createRoot(document.getElementById("root")!).render(<Window app={app} />);
void app.start();
