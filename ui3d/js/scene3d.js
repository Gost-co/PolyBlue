// PolyBlue 3D — Three.js piconet visualization.
// The master clock is a glowing core at the origin; every Bluetooth device
// is a node on a radar ring (angle = radarAngleDeg, radius ≈ estimated
// distance). Connected audio streams draw a beam to the core with latency
// packets traveling along it — packet speed and beam colour encode the
// live sync state (emerald = phase-locked, amber = drifting).
import * as THREE from "three";
import { OrbitControls } from "three/addons/controls/OrbitControls.js";

const COL = {
  audio: 0x22d3ee,
  audioDark: 0x0e7490,
  hid: 0xa78bfa,
  connecting: 0x38bdf8,
  paired: 0xf59e0b,
  nearby: 0x64748b,
  locked: 0x34d399,
  drift: 0xfbbf24,
  bad: 0xfb7185,
  coreOff: 0x3b4a63,
};

function distToRadius(m) {
  const d = typeof m === "number" && isFinite(m) ? m : 8;
  return 7 + Math.min(Math.max(d, 0.2), 30) * 0.52;
}

function baseRadius(dev) {
  if (dev.audio?.supportsAudio) return dev.category === "speaker" ? 0.95 : 0.85;
  if (dev.category === "gamepad") return 0.72;
  if (dev.category === "sensor") return 0.52;
  return 0.62;
}

function baseHeight(dev) {
  if (dev.audio?.supportsAudio) return 0.9;
  if (dev.category === "gamepad") return 1.7;
  if (dev.category === "hid") return 0.35;
  if (dev.category === "sensor") return -0.7;
  return 0.2;
}

function statusOf(dev) {
  if (dev.connected) return "connected";
  if (dev.phase && dev.phase !== "idle" && dev.phase !== "disconnected") return "connecting";
  if (dev.paired) return "paired";
  return "nearby";
}

function glowTexture() {
  const c = document.createElement("canvas");
  c.width = c.height = 128;
  const g = c.getContext("2d");
  const grad = g.createRadialGradient(64, 64, 0, 64, 64, 64);
  grad.addColorStop(0, "rgba(255,255,255,0.9)");
  grad.addColorStop(0.35, "rgba(255,255,255,0.32)");
  grad.addColorStop(1, "rgba(255,255,255,0)");
  g.fillStyle = grad;
  g.fillRect(0, 0, 128, 128);
  const tex = new THREE.CanvasTexture(c);
  return tex;
}

export class Scene3D {
  constructor(canvas, labelsEl, hooks = {}) {
    this.canvas = canvas;
    this.labelsEl = labelsEl;
    this.hooks = hooks;
    this.nodes = new Map(); // id -> node record
    this.selectedId = null;
    this.hoverId = null;
    this.followId = null;
    this.devices = [];
    this.sync = null;
    this.adapter = null;
    this.tween = null;
    this.pointerNdc = new THREE.Vector2(-10, -10);
    this.clock = new THREE.Clock();
    this.idleTimer = null;
    this.elapsed = 0;

    this.initRenderer();
    this.initWorld();
    this.bindPointer();
    this.resize();
    window.addEventListener("resize", () => this.resize());
    this.renderer.setAnimationLoop(() => this.tick());
  }

  initRenderer() {
    this.renderer = new THREE.WebGLRenderer({ canvas: this.canvas, antialias: true });
    this.renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
    this.scene = new THREE.Scene();
    this.scene.background = new THREE.Color(0x04060c);
    this.scene.fog = new THREE.FogExp2(0x04060c, 0.0072);

    this.camera = new THREE.PerspectiveCamera(55, 1, 0.1, 600);
    this.camera.position.set(27, 19, 35);

    this.controls = new OrbitControls(this.camera, this.canvas);
    this.controls.enableDamping = true;
    this.controls.dampingFactor = 0.06;
    this.controls.minDistance = 6;
    this.controls.maxDistance = 130;
    this.controls.maxPolarAngle = Math.PI * 0.62;
    this.controls.autoRotate = true;
    this.controls.autoRotateSpeed = 0.55;
    this.controls.addEventListener("start", () => {
      this.controls.autoRotate = false;
      this.tween = null;
      if (this.idleTimer) clearTimeout(this.idleTimer);
    });
    this.controls.addEventListener("end", () => {
      if (this.idleTimer) clearTimeout(this.idleTimer);
      this.idleTimer = setTimeout(() => { this.controls.autoRotate = true; }, 9000);
    });
  }

  initWorld() {
    const scene = this.scene;
    scene.add(new THREE.AmbientLight(0x8fb8ff, 0.55));
    const key = new THREE.DirectionalLight(0xd6ecff, 1.1);
    key.position.set(18, 26, 12);
    scene.add(key);

    // --- Core (master clock) ---
    this.core = new THREE.Group();
    this.coreLight = new THREE.PointLight(COL.audio, 60, 60, 1.8);
    this.core.add(this.coreLight);

    this.coreMesh = new THREE.Mesh(
      new THREE.IcosahedronGeometry(1.45, 2),
      new THREE.MeshBasicMaterial({ color: COL.audio })
    );
    this.core.add(this.coreMesh);

    this.coreWire = new THREE.Mesh(
      new THREE.IcosahedronGeometry(2.55, 1),
      new THREE.MeshBasicMaterial({ color: COL.audio, wireframe: true, transparent: true, opacity: 0.35 })
    );
    this.core.add(this.coreWire);

    this.coreRing = new THREE.Mesh(
      new THREE.TorusGeometry(3.5, 0.035, 10, 90),
      new THREE.MeshBasicMaterial({ color: COL.audio, transparent: true, opacity: 0.8 })
    );
    this.coreRing.rotation.x = Math.PI / 2.3;
    this.core.add(this.coreRing);

    const glowTex = glowTexture();
    this.glowTex = glowTex;
    this.coreGlow = new THREE.Sprite(
      new THREE.SpriteMaterial({ map: glowTex, color: COL.audio, transparent: true, opacity: 0.55, blending: THREE.AdditiveBlending, depthWrite: false })
    );
    this.coreGlow.scale.set(11, 11, 1);
    this.core.add(this.coreGlow);
    scene.add(this.core);

    // --- Polar floor grid ---
    const grid = new THREE.PolarGridHelper(27, 12, 7, 72, 0x155e9e, 0x0b2748);
    grid.position.y = -3.2;
    grid.material.transparent = true;
    grid.material.opacity = 0.5;
    scene.add(grid);

    // --- Starfield ---
    const starCount = 1400;
    const pos = new Float32Array(starCount * 3);
    for (let i = 0; i < starCount; i++) {
      const r = 95 + Math.random() * 110;
      const th = Math.random() * Math.PI * 2;
      const ph = Math.acos(2 * Math.random() - 1);
      pos[i * 3] = r * Math.sin(ph) * Math.cos(th);
      pos[i * 3 + 1] = Math.abs(r * Math.cos(ph)) * 0.7 - 12;
      pos[i * 3 + 2] = r * Math.sin(ph) * Math.sin(th);
    }
    const starGeo = new THREE.BufferGeometry();
    starGeo.setAttribute("position", new THREE.BufferAttribute(pos, 3));
    const stars = new THREE.Points(starGeo, new THREE.PointsMaterial({
      color: 0xbcd8ff, size: 1.15, sizeAttenuation: true, transparent: true, opacity: 0.75, fog: false,
    }));
    scene.add(stars);
  }

  // ---------- state sync ----------
  setSnapshot(state) {
    if (!state) return;
    this.devices = state.devices || [];
    this.sync = state.sync || null;
    this.adapter = state.adapter || null;

    const seen = new Set();
    for (const dev of this.devices) {
      seen.add(dev.id);
      let node = this.nodes.get(dev.id);
      if (!node) {
        node = this.createNode(dev);
        this.nodes.set(dev.id, node);
      }
      this.updateNodeData(node, dev);
    }
    for (const [id, node] of this.nodes) {
      if (!seen.has(id)) {
        this.destroyNode(node);
        this.nodes.delete(id);
        if (this.selectedId === id) this.selectedId = null;
        if (this.followId === id) this.followId = null;
      }
    }
    this.updateCoreColors();
  }

  createNode(dev) {
    const group = new THREE.Group();
    const r = baseRadius(dev);
    const mat = new THREE.MeshStandardMaterial({
      color: 0xffffff, roughness: 0.32, metalness: 0.25,
      emissive: 0x000000, emissiveIntensity: 1,
    });
    const mesh = new THREE.Mesh(new THREE.SphereGeometry(r, 36, 28), mat);
    mesh.userData.deviceId = dev.id;
    group.add(mesh);

    const ring = new THREE.Mesh(
      new THREE.TorusGeometry(r + 0.42, 0.04, 10, 64),
      new THREE.MeshBasicMaterial({ color: COL.audio, transparent: true, opacity: 0.85 })
    );
    ring.rotation.x = Math.PI / 2.6;
    ring.visible = !!dev.audio?.supportsAudio;
    group.add(ring);

    const glow = new THREE.Sprite(
      new THREE.SpriteMaterial({ map: this.glowTex, color: COL.audio, transparent: true, opacity: 0.4, blending: THREE.AdditiveBlending, depthWrite: false })
    );
    const gs = r * 7;
    glow.scale.set(gs, gs, 1);
    group.add(glow);

    // Beam + packets (shown when connected)
    const beamGeo = new THREE.BufferGeometry().setFromPoints([new THREE.Vector3(), new THREE.Vector3()]);
    const beamMat = new THREE.LineBasicMaterial({ color: COL.audio, transparent: true, opacity: 0.4 });
    const beam = new THREE.Line(beamGeo, beamMat);
    beam.frustumCulled = false;
    this.scene.add(beam);

    const packets = [];
    for (let i = 0; i < 4; i++) {
      const p = new THREE.Mesh(
        new THREE.SphereGeometry(0.14, 10, 8),
        new THREE.MeshBasicMaterial({ color: COL.audio, transparent: true, opacity: 0.95 })
      );
      p.visible = false;
      this.scene.add(p);
      packets.push(p);
    }

    const label = document.createElement("div");
    label.className = "node-label";
    label.style.opacity = "0";
    this.labelsEl.appendChild(label);

    const angle = THREE.MathUtils.degToRad(dev.radarAngleDeg || 0);
    const rad = distToRadius(dev.estimatedDistanceM);
    group.position.set(Math.cos(angle) * rad, baseHeight(dev), Math.sin(angle) * rad);
    this.scene.add(group);

    return {
      id: dev.id, group, mesh, ring, glow, beam, beamMat, packets, label,
      data: dev, angle, radius: rad,
      bobPhase: Math.random() * Math.PI * 2,
      labelSig: "", lastPos: group.position.clone(),
      prevFollowPos: null,
    };
  }

  updateNodeData(node, dev) {
    node.data = dev;
    const status = statusOf(dev);
    const isAudio = !!dev.audio?.supportsAudio;
    const mat = node.mesh.material;

    let color = COL.nearby;
    if (status === "connected") color = isAudio ? COL.audio : COL.hid;
    else if (status === "connecting") color = COL.connecting;
    else if (status === "paired") color = COL.paired;
    mat.color.setHex(color);
    mat.emissive.setHex(color);
    mat.emissiveIntensity = status === "connected" ? 0.55 : status === "nearby" ? 0.08 : 0.3;

    node.glow.material.color.setHex(color);
    node.glow.material.opacity = status === "connected" ? 0.5 : status === "nearby" ? 0.12 : 0.3;
    node.ring.visible = isAudio;
    node.ring.material.color.setHex(color);
    node.radius = distToRadius(dev.estimatedDistanceM);

    // Label content signature (name + codec + status)
    const codec = isAudio ? dev.audio.codec : dev.transport?.toUpperCase();
    const sig = `${dev.displayName || dev.name}|${codec}|${status}|${dev.id === this.selectedId}`;
    if (sig !== node.labelSig) {
      node.labelSig = sig;
      node.label.dataset.kind = status;
      node.label.classList.toggle("big", dev.id === this.selectedId);
      node.label.innerHTML = `${escapeHtml(dev.displayName || dev.name || dev.id)}${codec ? `<small>${escapeHtml(codec)}</small>` : ""}`;
    }
  }

  destroyNode(node) {
    this.scene.remove(node.group);
    this.scene.remove(node.beam);
    for (const p of node.packets) this.scene.remove(p);
    node.label.remove();
    node.mesh.geometry.dispose();
    node.mesh.material.dispose();
    node.beam.geometry.dispose();
    node.beamMat.dispose();
  }

  updateCoreColors() {
    const powered = this.adapter?.powered !== false;
    const locked = powered && this.sync?.syncLocked;
    const enabled = powered && this.sync?.enabled !== false;
    const col = !powered ? COL.coreOff : locked ? COL.locked : enabled ? COL.drift : COL.audio;
    this.coreMesh.material.color.setHex(col);
    this.coreWire.material.color.setHex(col);
    this.coreRing.material.color.setHex(col);
    this.coreGlow.material.color.setHex(col);
    this.coreLight.color.setHex(col);
    this.corePowered = powered;
    this.coreLocked = !!locked;
  }

  // ---------- interaction ----------
  bindPointer() {
    const el = this.canvas;
    let downX = 0, downY = 0, downT = 0;
    el.addEventListener("pointermove", (e) => {
      this.pointerNdc.set((e.clientX / window.innerWidth) * 2 - 1, -(e.clientY / window.innerHeight) * 2 + 1);
    });
    el.addEventListener("pointerdown", (e) => {
      downX = e.clientX; downY = e.clientY; downT = performance.now();
      this.tween = null;
    });
    el.addEventListener("pointerup", (e) => {
      const moved = Math.hypot(e.clientX - downX, e.clientY - downY);
      if (moved > 6 || performance.now() - downT > 450) return;
      const id = this.pickAt(e.clientX, e.clientY);
      this.hooks.onSelect?.(id);
    });
  }

  pickAt(clientX, clientY) {
    const ndc = new THREE.Vector2(
      (clientX / window.innerWidth) * 2 - 1,
      -(clientY / window.innerHeight) * 2 + 1
    );
    const ray = new THREE.Raycaster();
    ray.setFromCamera(ndc, this.camera);
    const meshes = [...this.nodes.values()].map((n) => n.mesh);
    const hits = ray.intersectObjects(meshes, false);
    return hits.length ? hits[0].object.userData.deviceId : null;
  }

  select(id, { fly = true } = {}) {
    this.selectedId = id;
    this.followId = id;
    for (const node of this.nodes.values()) node.labelSig = ""; // force label restyle
    if (id) {
      const node = this.nodes.get(id);
      if (node) node.prevFollowPos = node.group.position.clone();
      if (fly) this.focusDevice(id);
      this.controls.autoRotate = false;
    } else {
      this.followId = null;
    }
  }

  focusDevice(id) {
    const node = this.nodes.get(id);
    if (!node) return;
    const target = node.group.position.clone();
    const dir = target.clone().setY(0).normalize();
    if (dir.lengthSq() < 0.001) dir.set(1, 0, 0);
    const camPos = target.clone().add(dir.multiplyScalar(10.5)).add(new THREE.Vector3(0, 4.5, 0));
    this.flyTo(camPos, target);
  }

  flyView(name) {
    this.followId = null;
    this.selectedId = this.selectedId; // keep selection highlight, stop tracking
    const views = {
      orbit: [new THREE.Vector3(27, 19, 35), new THREE.Vector3(0, 0, 0)],
      top: [new THREE.Vector3(0.01, 58, 0.01), new THREE.Vector3(0, 0, 0)],
      core: [new THREE.Vector3(8.5, 4.5, 10.5), new THREE.Vector3(0, 0, 0)],
      reset: [new THREE.Vector3(27, 19, 35), new THREE.Vector3(0, 0, 0)],
    };
    const v = views[name] || views.orbit;
    this.controls.autoRotate = name === "orbit" || name === "reset";
    this.flyTo(v[0], v[1]);
  }

  flyTo(camPos, target) {
    this.tween = {
      t: 0,
      fromPos: this.camera.position.clone(), toPos: camPos.clone(),
      fromTg: this.controls.target.clone(), toTg: target.clone(),
    };
    this.controls.autoRotate = false;
  }

  // ---------- per-frame ----------
  tick() {
    const dt = Math.min(this.clock.getDelta(), 0.05);
    this.elapsed += dt;
    const t = this.elapsed;

    // camera tween
    if (this.tween) {
      const tw = this.tween;
      tw.t += dt / 1.15;
      const k = Math.min(tw.t, 1);
      const e = k < 0.5 ? 2 * k * k : 1 - Math.pow(-2 * k + 2, 2) / 2;
      this.camera.position.lerpVectors(tw.fromPos, tw.toPos, e);
      this.controls.target.lerpVectors(tw.fromTg, tw.toTg, e);
      if (k >= 1) {
        this.tween = null;
        const node = this.followId ? this.nodes.get(this.followId) : null;
        if (node) node.prevFollowPos = node.group.position.clone();
      }
    }

    // hover pick (raycast once per frame)
    const ray = new THREE.Raycaster();
    ray.setFromCamera(this.pointerNdc, this.camera);
    const meshes = [...this.nodes.values()].map((n) => n.mesh);
    const hits = ray.intersectObjects(meshes, false);
    const newHover = hits.length ? hits[0].object.userData.deviceId : null;
    if (newHover !== this.hoverId) {
      this.hoverId = newHover;
      this.canvas.style.cursor = newHover ? "pointer" : "grab";
      this.hooks.onHover?.(newHover);
    }

    // core animation
    const powered = this.corePowered !== false;
    this.coreWire.rotation.y += dt * (powered ? 0.22 : 0.03);
    this.coreWire.rotation.x += dt * 0.09;
    this.coreRing.rotation.z += dt * (powered ? 0.4 : 0.05);
    const pulse = this.coreLocked ? 1 + Math.sin(t * 2.4) * 0.05 : 1;
    this.coreMesh.scale.setScalar(pulse * (powered ? 1 : 0.8));
    this.coreGlow.material.opacity = (powered ? 0.5 : 0.15) * (this.coreLocked ? 1 + Math.sin(t * 2.4) * 0.12 : 1);
    this.coreLight.intensity = powered ? 55 + Math.sin(t * 2.4) * (this.coreLocked ? 16 : 4) : 6;

    const smooth = 1 - Math.exp(-dt * 3.2);

    for (const node of this.nodes.values()) {
      const dev = node.data;
      const status = statusOf(dev);
      const isAudio = !!dev.audio?.supportsAudio;

      // orbit animation for connected devices; static radar angle otherwise
      const orbitSpeed = status === "connected" ? 0.035 : status === "connecting" ? 0.12 : 0.004;
      if (status !== "nearby") node.angle += dt * orbitSpeed;
      else if (typeof dev.radarAngleDeg === "number") node.angle = THREE.MathUtils.degToRad(dev.radarAngleDeg);

      const desired = new THREE.Vector3(
        Math.cos(node.angle) * node.radius,
        baseHeight(dev) + Math.sin(t * 1.3 + node.bobPhase) * 0.28,
        Math.sin(node.angle) * node.radius
      );
      node.group.position.lerp(desired, smooth);

      // scale / pulse
      const selected = dev.id === this.selectedId;
      const hovered = dev.id === this.hoverId;
      let s = selected ? 1.38 : hovered ? 1.22 : 1;
      if (status === "connecting") s *= 1 + Math.sin(t * 7) * 0.1;
      node.group.scale.setScalar(s);
      node.ring.rotation.z += dt * (status === "connecting" ? 2.4 : 0.6);
      node.mesh.material.emissiveIntensity =
        (status === "connected" ? 0.55 : status === "nearby" ? 0.08 : 0.3) +
        (selected ? 0.6 : 0) + (hovered ? 0.35 : 0) +
        (status === "connecting" ? Math.sin(t * 7) * 0.25 : 0);

      // follow selected device (translate camera rig by its motion)
      if (this.followId === dev.id && !this.tween && node.prevFollowPos) {
        const delta = node.group.position.clone().sub(node.prevFollowPos);
        if (delta.lengthSq() > 0) {
          this.camera.position.add(delta);
          this.controls.target.add(delta);
        }
        node.prevFollowPos.copy(node.group.position);
      }

      // beam + packets
      const showBeam = status === "connected" && powered;
      node.beam.visible = showBeam;
      for (const p of node.packets) p.visible = showBeam;
      if (showBeam) {
        const from = new THREE.Vector3();
        const dirTo = node.group.position.clone().normalize();
        from.copy(dirTo.multiplyScalar(3.1));
        const attr = node.beam.geometry.getAttribute("position");
        attr.setXYZ(0, from.x, from.y, from.z);
        const end = node.group.position.clone().multiplyScalar(0.94);
        attr.setXYZ(1, end.x, end.y, end.z);
        attr.needsUpdate = true;

        let beamCol = COL.audio;
        if (isAudio) {
          const pd = Math.abs(dev.audio.phaseDeltaMs || 0);
          beamCol = pd <= 1 ? COL.locked : pd <= 6 ? COL.audio : pd <= 15 ? COL.drift : COL.bad;
        } else {
          beamCol = COL.hid;
        }
        node.beamMat.color.setHex(beamCol);
        node.beamMat.opacity = selected || hovered ? 0.75 : 0.38;

        const applied = dev.audio?.appliedDelayMs || 0;
        const speed = 0.16 + (1 - Math.min(applied, 300) / 300) * 0.3;
        node.packets.forEach((p, i) => {
          const pt = (t * speed + i / node.packets.length) % 1;
          p.position.lerpVectors(from, end, pt);
          p.material.color.setHex(beamCol);
          const sc = 0.7 + Math.sin(pt * Math.PI) * 0.7;
          p.scale.setScalar(sc);
        });
      }

      // label projection
      const v = node.group.position.clone();
      v.y += baseRadius(dev) * node.group.scale.y + 0.55;
      v.project(this.camera);
      const behind = v.z > 1;
      const show = !behind && (status === "connected" || status === "connecting" || selected || hovered || status === "paired");
      if (show) {
        const x = (v.x * 0.5 + 0.5) * window.innerWidth;
        const y = (-v.y * 0.5 + 0.5) * window.innerHeight;
        node.label.style.opacity = status === "nearby" ? "0.55" : "1";
        node.label.style.transform = `translate(${x.toFixed(1)}px, ${y.toFixed(1)}px) translate(-50%, -150%)`;
      } else {
        node.label.style.opacity = "0";
      }
    }

    this.controls.update();
    this.renderer.render(this.scene, this.camera);
  }

  resize() {
    const w = window.innerWidth, h = window.innerHeight;
    this.renderer.setSize(w, h, false);
    this.camera.aspect = w / h;
    this.camera.updateProjectionMatrix();
  }
}

function escapeHtml(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => (
    { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]
  ));
}
