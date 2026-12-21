// PolyBlue 3D — boot: wire the daemon client, the Three.js scene and the
// DOM panels together. Selection flows both ways (click a 3D node or a
// list row); the scene flies the camera to list selections and gently
// tracks the selected device as it orbits the core.
import { PolyBlueClient } from "./api.js";
import { Scene3D } from "./scene3d.js";
import { UIPanels } from "./ui.js";

const client = new PolyBlueClient();
const scene = new Scene3D(
  document.getElementById("gl"),
  document.getElementById("labels"),
  {
    onSelect: (id) => ui.select(id, { fly: false }),
    onHover: () => {},
  }
);
const ui = new UIPanels(client, scene);

let booted = false;
let wasConnected = false;
client.on((kind, payload, state) => {
  if (kind === "snapshot" && state) {
    scene.setSnapshot(state);
    if (!booted) {
      booted = true;
      document.getElementById("loader").classList.add("done");
    }
  } else if ((kind === "device" || kind === "device-removed") && state) {
    scene.setSnapshot(state);
  } else if ((kind === "sync" || kind === "adapter") && state) {
    scene.setSnapshot(state);
  } else if (kind === "connection") {
    if (payload && !wasConnected) {
      if (booted) ui.toast("Daemon link restored", "ok");
    } else if (!payload && wasConnected) {
      ui.toast("Daemon link lost — retrying…", "error");
    }
    wasConnected = payload;
  }
});

client.connect();
setTimeout(() => {
  if (!booted) {
    const p = document.querySelector("#loader p");
    if (p) p.textContent = "Still waiting — is the PolyBlue daemon running on :4720?";
  }
}, 6000);
