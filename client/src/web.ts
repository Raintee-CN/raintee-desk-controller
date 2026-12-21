import "./app.css";
import { mount } from "svelte";
import WebConsole from "./lib/WebConsole.svelte";

// A fragment is local to this tab. Remove it before rendering or making a request.
function consumeCode() {
  const code = new URLSearchParams(location.hash.slice(1)).get("pair");
  if (location.hash) history.replaceState(null, "", location.pathname + location.search);
  return code;
}
mount(WebConsole, { target: document.getElementById("app")!, props: { consumeCode } });
