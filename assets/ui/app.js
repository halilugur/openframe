(() => {
  const openframe = window.openframe;
  if (!openframe) {
    document.body.innerHTML = "<p style='padding:24px;color:#fff'>window.openframe bridge not found.</p>";
    return;
  }

  // --- ViewStore (VIEW_PROTOCOL = 2) ---
  const store = {
    parts: new Map(),
    versions: new Map(),
    view: null,
    apply(msg) {
      if (!msg || msg.type !== "changed" || msg.protocol !== 2) return null;
      if (msg.full) {
        this.parts.clear();
        this.view = null;
      } else if (!this.view) {
        return null;
      }
      for (const g of msg.gone || []) {
        this.parts.delete(g);
      }
      for (const [name, val] of Object.entries(msg.parts || {})) {
        const v = (msg.versions || {})[name] || 0;
        if (!msg.full && v <= (this.versions.get(name) || 0)) continue;
        this.parts.set(name, val);
        this.versions.set(name, v);
      }
      const view = {};
      const project = {};
      for (const [k, v] of this.parts) {
        if (k.startsWith("project.")) project[k.slice(8)] = v;
        else view[k] = v;
      }
      view.project = project;
      this.view = view;
      return view;
    },
  };

  // --- App State ---
  const state = {
    view: null,
    playheadS: 0,
    playing: false,
    loop: false,
    pxPerSec: 80,
    selectedClipId: null,
    styles: [],
    captionLooks: [],
    sounds: [],
    titlePresets: [],
    fonts: [],
    peaksCache: new Map(),
    thumbCache: new Map(),
    lastExportPath: null,
    rafId: null,
    lastTick: 0,
    videoDecks: [
      { id: "stage-video", clipId: null, asset: null, pendingSeek: null },
      { id: "stage-video-b", clipId: null, asset: null, pendingSeek: null },
    ],
    activeAudioAsset: null,
    activeVoiceAsset: null,
    activeAudioClipId: null,
    activeVoiceClipId: null,
    pendingAudioSeek: null,
    pendingVoiceSeek: null,
    mirrorOpen: false,
    lastMirrorPushMs: 0,
  };

  const $ = (id) => document.getElementById(id);

  // Apply deferred seeks once newly loaded media metadata arrives
  for (const deck of state.videoDecks) {
    $(deck.id).addEventListener("loadedmetadata", () => {
      if (deck.pendingSeek !== null) {
        const t = deck.pendingSeek;
        deck.pendingSeek = null;
        try { $(deck.id).currentTime = t; } catch (_) {}
      }
    });
  }
  $("stage-audio").addEventListener("loadedmetadata", () => {
    if (state.pendingAudioSeek !== null) {
      const t = state.pendingAudioSeek;
      state.pendingAudioSeek = null;
      try { $("stage-audio").currentTime = t; } catch (_) {}
    }
  });
  $("stage-voice").addEventListener("loadedmetadata", () => {
    if (state.pendingVoiceSeek !== null) {
      const t = state.pendingVoiceSeek;
      state.pendingVoiceSeek = null;
      try { $("stage-voice").currentTime = t; } catch (_) {}
    }
  });

  function mediaUrl(path) {
    if (!path) return "";
    if (/^[\\/]{2}/.test(path)) return "about:blank";
    if (!path.startsWith("/")) return "about:blank";
    const segs = path.slice(1).split("/").filter(Boolean).map(encodeURIComponent).join("/");
    return `openframe-app://app/media/${segs}`;
  }

  function fmtTime(sec) {
    const s = Math.max(0, sec || 0);
    const m = Math.floor(s / 60);
    const rem = s - m * 60;
    const whole = Math.floor(rem);
    const frames = Math.floor((rem - whole) * 30);
    return `${String(m).padStart(2, "0")}:${String(whole).padStart(2, "0")}.${String(frames).padStart(2, "0")}`;
  }

  function showToast(msg) {
    const t = $("toast");
    t.textContent = msg;
    t.classList.remove("hidden");
    clearTimeout(showToast._timer);
    showToast._timer = setTimeout(() => t.classList.add("hidden"), 2800);
  }

  async function call(ch, ...args) {
    try {
      return await openframe.invoke(ch, ...args);
    } catch (err) {
      showToast(String(err));
      throw err;
    }
  }

  // --- Screen switching ---
  function setScreen(hasProject) {
    $("start-screen").classList.toggle("hidden", hasProject);
    $("editor-screen").classList.toggle("hidden", !hasProject);
  }

  // --- Playback & Preview ---
  function totalDuration() {
    const v = state.view;
    if (!v) return 0;
    let d = v.durationS || 0;
    for (const c of v.project?.clips || []) {
      const spd = c.speed || 1;
      const end = c.atS + (c.outS - c.inS) / spd;
      if (end > d) d = end;
    }
    return Math.max(d, 0.1);
  }

  function activeClipAt(kind, t) {
    const clips = state.view?.project?.clips || [];
    const tracks = state.view?.project?.trackState || {};
    const hidden = new Set(tracks.hidden || []);
    const muted = new Set(tracks.muted || []);

    const matches = clips.filter((c) => {
      if (c.off) return false;
      const isAudioTrack = c.track.startsWith("A");
      const isPng = (c.asset || "").toLowerCase().endsWith(".png");
      if (kind === "audio" && !isAudioTrack) return false;
      if (kind === "music" && c.track !== "A2") return false;
      if (kind === "voice" && c.track !== "A1") return false;
      if (kind === "video" && (isAudioTrack || isPng)) return false;
      if (kind === "overlay-v2" && (c.track !== "V2" || !isPng)) return false;
      if (kind === "overlay-v3" && (c.track !== "V3" || !isPng)) return false;
      if ((kind === "video" || kind.startsWith("overlay-")) && hidden.has(c.track)) return false;
      if ((kind === "audio" || kind === "music" || kind === "voice") && (muted.has(c.track) || c.muted)) return false;
      const spd = c.speed || 1;
      const end = c.atS + (c.outS - c.inS) / spd;
      return t >= c.atS - 0.01 && t < end;
    });
    matches.sort((a, b) => (a.track === "V1" ? 1 : -1) - (b.track === "V1" ? 1 : -1));
    return matches[0] || null;
  }

  function activeVideoClipsAt(t) {
    const clips = state.view?.project?.clips || [];
    const tracks = state.view?.project?.trackState || {};
    const hidden = new Set(tracks.hidden || []);
    const matches = clips.filter((c) => {
      if (c.off) return false;
      const isAudioTrack = c.track.startsWith("A");
      const isPng = (c.asset || "").toLowerCase().endsWith(".png");
      if (isAudioTrack || isPng || hidden.has(c.track)) return false;
      const spd = c.speed || 1;
      const end = c.atS + (c.outS - c.inS) / spd;
      return t >= c.atS - 0.01 && t < end;
    });
    matches.sort((a, b) => a.atS - b.atS);
    return matches.slice(-2);
  }

  function clamp01(v) {
    return Math.max(0, Math.min(1, v));
  }

  function computeOverlayMotion(ovClip, t) {
    const spd = ovClip.speed || 1;
    const dur = Math.max(0.05, (ovClip.outS - ovClip.inS) / spd);
    const localT = t - ovClip.atS;
    const anim = ovClip.anim || "slide-up";
    const inD = Math.min(Math.max(0, ovClip.fadeInS ?? 0.60), dur * 0.45);
    const outD = Math.min(Math.max(0, ovClip.fadeOutS ?? 0.55), dur * 0.45);
    const pIn = inD > 0.01 ? clamp01(localT / inD) : 1;
    const pOut = outD > 0.01 ? clamp01((dur - localT) / outD) : 1;
    const eIn = 1 - Math.pow(1 - pIn, 3);
    const eOut = 1 - Math.pow(1 - pOut, 3);
    const baseOp = ovClip.transform?.opacity ?? 1;

    if (anim === "none") {
      return { opacity: baseOp, tx: 0, ty: 0, sc: 1, blur: 0 };
    }
    const opacity = baseOp * Math.min(eIn, eOut);
    const blur = ((1 - eIn) + (1 - eOut)) * (anim === "fade" ? 2.0 : 3.5);
    let tx = 0;
    let ty = 0;
    let sc = 1;
    if (anim === "slide-up") {
      ty = (1 - eIn) * 28 - (1 - eOut) * 14;
    } else if (anim === "slide-left") {
      tx = -(1 - eIn) * 42 + (1 - eOut) * 18;
    } else if (anim === "zoom-in") {
      ty = (1 - eIn) * 10;
      sc = 0.94 + 0.06 * eIn + (1 - eOut) * 0.02;
    }
    return { opacity, tx, ty, sc, blur };
  }

  function syncVideoDeck(deck, vClip, opacity, zIndex, forceSeek) {
    const vid = $(deck.id);
    vid.style.zIndex = String(zIndex);
    if (!vClip) {
      deck.clipId = null;
      if (!vid.paused) vid.pause();
      vid.style.opacity = "0";
      return;
    }
    const url = mediaUrl(vClip.asset);
    const clipChanged = deck.clipId !== vClip.id;
    const assetChanged = deck.asset !== url;
    deck.clipId = vClip.id;

    const spd = vClip.speed || 1;
    const targetMediaTime = Math.max(0, vClip.inS + (state.playheadS - vClip.atS) * spd);

    if (assetChanged) {
      deck.asset = url;
      deck.pendingSeek = targetMediaTime;
      vid.src = url;
      vid.load();
    } else if (forceSeek || clipChanged || !state.playing) {
      if (vid.readyState >= 1) {
        if (Math.abs((vid.currentTime || 0) - targetMediaTime) > 0.04) {
          try { vid.currentTime = targetMediaTime; } catch (_) {}
        }
      } else {
        deck.pendingSeek = targetMediaTime;
      }
    } else if (!vid.seeking && vid.readyState >= 2 && Math.abs((vid.currentTime || 0) - targetMediaTime) > 0.35) {
      try { vid.currentTime = targetMediaTime; } catch (_) {}
    }

    if (Math.abs(vid.playbackRate - spd) > 0.001) vid.playbackRate = spd;
    const wantMuted = Boolean(vClip.muted);
    if (vid.muted !== wantMuted) vid.muted = wantMuted;

    const tr = vClip.transform || { opacity: 1, scale: 1, x: 0, y: 0, rotation: 0 };
    const gr = vClip.grade || {};
    const cVal = Number(gr.contrast ?? 1).toFixed(2);
    const sVal = Number(gr.saturation ?? 1).toFixed(2);
    const bVal = Number(1 + (gr.exposure ?? 0)).toFixed(2);
    vid.style.opacity = String(opacity);
    vid.style.filter = (cVal !== "1.00" || sVal !== "1.00" || bVal !== "1.00")
      ? `brightness(${bVal}) contrast(${cVal}) saturate(${sVal})`
      : "none";
    vid.style.transform = `translate(${(tr.x || 0) * 180}px, ${(tr.y || 0) * 100}px) scale(${tr.scale ?? 1}) rotate(${tr.rotation || 0}deg)`;
    if (state.playing && vid.paused) vid.play().catch(() => {});
    if (!state.playing && !vid.paused) vid.pause();
  }

  function syncAudioChannel(el, clip, trackStateKey, forceSeek) {
    const idKey = `active${trackStateKey}ClipId`;
    const assetKey = `active${trackStateKey}Asset`;
    const seekKey = `pending${trackStateKey}Seek`;
    if (clip) {
      const url = mediaUrl(clip.asset);
      const clipChanged = state[idKey] !== clip.id;
      const assetChanged = state[assetKey] !== url;
      state[idKey] = clip.id;
      const spd = clip.speed || 1;
      const targetTime = Math.max(0, clip.inS + (state.playheadS - clip.atS) * spd);
      if (assetChanged) {
        state[assetKey] = url;
        state[seekKey] = targetTime;
        el.src = url;
        el.load();
      } else if (forceSeek || clipChanged || !state.playing) {
        if (el.readyState >= 1) {
          if (Math.abs((el.currentTime || 0) - targetTime) > 0.04) {
            try { el.currentTime = targetTime; } catch (_) {}
          }
        } else {
          state[seekKey] = targetTime;
        }
      }
      if (Math.abs(el.playbackRate - spd) > 0.001) el.playbackRate = spd;
      const vol = Number($("master-vol").value || 0.85);
      if (Math.abs(el.volume - vol) > 0.001) el.volume = vol;
      if (state.playing && el.paused) el.play().catch(() => {});
      if (!state.playing && !el.paused) el.pause();
    } else {
      state[idKey] = null;
      if (!el.paused) el.pause();
    }
  }

  function syncMediaElements(forceSeek = false) {
    const aud = $("stage-audio");
    const voice = $("stage-voice");
    const ov2 = $("stage-overlay-v2");
    const ov3 = $("stage-overlay-v3");
    const empty = $("stage-empty");
    const vClips = activeVideoClipsAt(state.playheadS);
    const aClip = activeClipAt("music", state.playheadS) || activeClipAt("audio", state.playheadS);
    const voxClip = activeClipAt("voice", state.playheadS);
    const ov2Clip = activeClipAt("overlay-v2", state.playheadS);
    const ov3Clip = activeClipAt("overlay-v3", state.playheadS);

    const [deck0, deck1] = state.videoDecks;
    if (vClips.length === 0) {
      empty.classList.remove("hidden");
      syncVideoDeck(deck0, null, 0, 1, forceSeek);
      syncVideoDeck(deck1, null, 0, 1, forceSeek);
    } else if (vClips.length === 1) {
      empty.classList.add("hidden");
      const c = vClips[0];
      const baseOp = c.transform?.opacity ?? 1;
      // Keep whichever deck already holds this clip so handoffs never flicker/reload
      const useDeck1 = deck1.clipId === c.id && deck0.clipId !== c.id;
      if (useDeck1) {
        syncVideoDeck(deck0, null, 0, 1, forceSeek);
        syncVideoDeck(deck1, c, baseOp, 2, forceSeek);
      } else {
        syncVideoDeck(deck0, c, baseOp, 2, forceSeek);
        syncVideoDeck(deck1, null, 0, 1, forceSeek);
      }
    } else {
      empty.classList.add("hidden");
      const [clipA, clipB] = vClips;
      const spdA = clipA.speed || 1;
      const endA = clipA.atS + (clipA.outS - clipA.inS) / spdA;
      const overlapDur = Math.max(0.05, endA - clipB.atS);
      const mix = clamp01((state.playheadS - clipB.atS) / overlapDur);
      const s = mix * mix * (3 - 2 * mix);
      const opA = (clipA.transform?.opacity ?? 1) * (1 - s);
      const opB = (clipB.transform?.opacity ?? 1) * s;

      // Pin each clip to its existing deck if already loaded there
      const pinAB = deck0.clipId === clipA.id || deck1.clipId === clipB.id || (deck0.clipId !== clipB.id && deck1.clipId !== clipA.id);
      if (pinAB) {
        syncVideoDeck(deck0, clipA, opA, 1, forceSeek);
        syncVideoDeck(deck1, clipB, opB, 2, forceSeek);
      } else {
        syncVideoDeck(deck1, clipA, opA, 1, forceSeek);
        syncVideoDeck(deck0, clipB, opB, 2, forceSeek);
      }
    }

    // Transparent V2 / V3 overlays with deterministic 60fps cubic ease-out motion
    for (const [el, ovClip] of [[ov2, ov2Clip], [ov3, ov3Clip]]) {
      if (ovClip) {
        const u = mediaUrl(ovClip.asset);
        if (el.dataset.src !== u) {
          el.dataset.src = u;
          el.src = u;
        }
        const m = computeOverlayMotion(ovClip, state.playheadS);
        const tr = ovClip.transform || { scale: 1, x: 0, y: 0, rotation: 0 };
        const baseX = (tr.x || 0) * 180;
        const baseY = (tr.y || 0) * 100;
        const baseScale = tr.scale ?? 1;
        el.style.opacity = String(m.opacity);
        el.style.transform = `translate(${(baseX + m.tx).toFixed(2)}px, ${(baseY + m.ty).toFixed(2)}px) scale(${(baseScale * m.sc).toFixed(4)}) rotate(${tr.rotation || 0}deg)`;
        el.style.filter = m.blur > 0.05 ? `blur(${m.blur.toFixed(2)}px)` : "none";
        el.classList.remove("hidden");
      } else {
        el.style.opacity = "0";
        el.style.filter = "none";
        el.classList.add("hidden");
      }
    }

    syncAudioChannel(aud, aClip, "Audio", forceSeek);
    syncAudioChannel(voice, (voxClip && (!aClip || voxClip.id !== aClip.id)) ? voxClip : null, "Voice", forceSeek);

    // Active marker HUD with smooth CSS opacity/transform transition
    const hud = $("stage-marker-hud");
    const markers = state.view?.markers || [];
    const near = markers.find((m) => Math.abs(m.atS - state.playheadS) < 0.8);
    if (near) {
      hud.textContent = `⚑ ${near.label || "İşaretçi"}`;
      hud.classList.add("is-visible");
    } else {
      hud.classList.remove("is-visible");
    }

    if (state.mirrorOpen) {
      const nowMs = performance.now();
      if (forceSeek || nowMs - state.lastMirrorPushMs > 60) {
        state.lastMirrorPushMs = nowMs;
        const primary = vClips[vClips.length - 1] || null;
        const relTime = primary ? Math.max(0, primary.inS + (state.playheadS - primary.atS) * (primary.speed || 1)) : 0;
        openframe.invoke("mirrorClock", {
          t: state.playheadS,
          mediaTime: relTime,
          asset: primary ? primary.asset : null,
          playing: state.playing,
        }).catch(() => {});
      }
    }
  }

  function updatePlayheadUI() {
    $("timecode").textContent = `${fmtTime(state.playheadS)} / ${fmtTime(totalDuration())}`;
    const line = document.querySelector(".playhead-line");
    if (line) {
      line.style.left = `${130 + state.playheadS * state.pxPerSec}px`;
    }
  }

  function tickPlayback(now) {
    if (!state.playing) return;
    const dt = (now - state.lastTick) / 1000;
    state.lastTick = now;
    const dur = totalDuration();

    const aud = $("stage-audio");
    const aClip = activeClipAt("music", state.playheadS) || activeClipAt("audio", state.playheadS);
    // Use hardware audio clock as master when an audio clip is actively playing
    if (
      aClip &&
      state.activeAudioClipId === aClip.id &&
      !aud.paused &&
      !aud.seeking &&
      aud.readyState >= 2
    ) {
      const spd = aClip.speed || 1;
      const audioTimelineS = aClip.atS + (aud.currentTime - aClip.inS) / spd;
      if (Number.isFinite(audioTimelineS) && audioTimelineS >= aClip.atS - 0.05) {
        state.playheadS = audioTimelineS;
      } else {
        state.playheadS += dt;
      }
    } else {
      state.playheadS += dt;
    }

    if (state.playheadS >= dur) {
      if (state.loop) {
        state.playheadS = 0;
        syncMediaElements(true);
      } else {
        state.playheadS = dur;
        setPlaying(false);
        return;
      }
    }
    updatePlayheadUI();
    syncMediaElements(false);
    state.rafId = requestAnimationFrame(tickPlayback);
  }

  function setPlaying(on) {
    state.playing = on;
    $("btn-play").textContent = on ? "⏸" : "▶";
    if (on) {
      if (state.playheadS >= totalDuration() - 0.05) state.playheadS = 0;
      state.lastTick = performance.now();
      syncMediaElements(true);
      state.rafId = requestAnimationFrame(tickPlayback);
    } else {
      if (state.rafId) cancelAnimationFrame(state.rafId);
      syncMediaElements(false);
    }
  }

  function seekTo(t) {
    state.playheadS = Math.max(0, Math.min(t, totalDuration()));
    updatePlayheadUI();
    syncMediaElements(true);
  }

  // --- Render View ---
  function renderView(view) {
    state.view = view;
    if (!view) {
      setScreen(false);
      refreshStartScreen();
      return;
    }
    setScreen(true);

    $("project-title").textContent = view.projectName || view.project?.name || "Proje";
    $("save-badge").textContent = view.saveState === "dirty" ? "Kaydedilmemiş *" : "Kaydedildi";
    $("btn-undo").disabled = !view.canUndo;
    $("btn-redo").disabled = !view.canRedo;
    $("btn-undo").title = view.undoLabel ? `Geri Al: ${view.undoLabel}` : "Geri Al";

    // Sequences dropdown
    const seqSel = $("seq-select");
    seqSel.innerHTML = "";
    for (const s of view.sequences || []) {
      const opt = document.createElement("option");
      opt.value = s.id;
      opt.textContent = `${s.name} (${fmtTime(s.durationS)})`;
      if (s.open) opt.selected = true;
      seqSel.appendChild(opt);
    }

    // Format
    const fmt = view.project?.format || { width: 1920, height: 1080, fps: 30 };
    $("proj-w").value = fmt.width;
    $("proj-h").value = fmt.height;
    $("proj-fps").value = fmt.fps;
    const presetKey = `${fmt.width}x${fmt.height}`;
    const fmtSel = $("format-preset");
    if ([...fmtSel.options].some((o) => o.value === presetKey)) fmtSel.value = presetKey;

    const guidesOn = Boolean(view.project?.guides && (view.project.guides.x?.length || view.project.guides.y?.length));
    $("proj-guides-on").checked = guidesOn;
    $("stage-guides").classList.toggle("hidden", !guidesOn);

    renderMediaBin();
    renderMarkers();
    renderInspector();
    renderTimeline();
    renderTranscriptChips(view.transcript || []);
    updatePlayheadUI();
    syncMediaElements(false);
  }

  async function ensureThumbnail(path) {
    if (state.thumbCache.has(path)) return state.thumbCache.get(path);
    const out = await openframe.invoke("thumbnail", path, 0.5).catch(() => null);
    state.thumbCache.set(path, out || "");
    return out;
  }

  async function ensurePeaks(path) {
    if (state.peaksCache.has(path)) return state.peaksCache.get(path);
    const res = await openframe.invoke("peaks", path, 64).catch(() => null);
    state.peaksCache.set(path, Array.isArray(res) ? res : []);
    return state.peaksCache.get(path);
  }

  function renderMediaBin() {
    const box = $("media-list");
    const items = state.view?.project?.media || [];
    if (!items.length) {
      box.innerHTML = `<p class="hint-text">Henüz medya yok. "+ Medya İçe Aktar" ile video veya ses ekleyin.</p>`;
      return;
    }
    box.innerHTML = "";
    for (const item of items) {
      const card = document.createElement("div");
      card.className = "media-card";
      const dur = item.media?.durationS ? `${item.media.durationS.toFixed(1)}s` : "—";
      const res = item.media?.width ? `${item.media.width}×${item.media.height}` : item.media?.hasAudio ? "Ses" : "Medya";
      const thumbImg = document.createElement("img");
      thumbImg.className = "media-thumb";
      thumbImg.alt = item.name || "";
      if (item.media?.hasVideo) {
        ensureThumbnail(item.path).then((tp) => {
          if (tp) thumbImg.src = mediaUrl(tp);
        });
      }
      const info = document.createElement("div");
      info.className = "media-info";
      info.innerHTML = `
        <div class="media-name" title="${item.path}">${item.name || item.id}</div>
        <div class="media-sub">${res} • ${dur}</div>
        <div class="media-btns">
          <button class="btn-xs btn-place">+ Çizelgeye Ekle</button>
          <button class="btn-xs btn-del-media">Sil</button>
        </div>
      `;
      info.querySelector(".btn-place").onclick = async () => {
        const track = item.media?.hasVideo ? "V1" : "A2";
        const outS = item.media?.durationS || 3.0;
        await call("placeClip", track, item.path, state.playheadS, 0, outS, item.name || "Klip");
      };
      info.querySelector(".btn-del-media").onclick = () => call("removeMedia", item.id);
      card.appendChild(thumbImg);
      card.appendChild(info);
      box.appendChild(card);
    }
  }

  function renderMarkers() {
    const ul = $("markers-list");
    const markers = state.view?.markers || [];
    ul.innerHTML = markers.length ? "" : `<li class="hint-text">İşaretçi yok.</li>`;
    for (const m of markers) {
      const li = document.createElement("li");
      li.className = "compact-item";
      li.innerHTML = `
        <span style="cursor:pointer">⚑ <strong>${m.label || "İşaretçi"}</strong> (${fmtTime(m.atS)})</span>
        <button class="btn-xs">Sil</button>
      `;
      li.querySelector("span").onclick = () => seekTo(m.atS);
      li.querySelector("button").onclick = () => call("clearMarkers", m.id);
      ul.appendChild(li);
    }
  }

  function renderInspector() {
    const clip = (state.view?.project?.clips || []).find((c) => c.id === state.selectedClipId);
    $("clip-none").classList.toggle("hidden", Boolean(clip));
    $("clip-form").classList.toggle("hidden", !clip);
    if (!clip) return;

    $("insp-clip-name").textContent = clip.label || clip.id;
    $("insp-clip-track").textContent = clip.track;
    $("insp-at").value = (clip.atS ?? 0).toFixed(2);
    $("insp-in").value = (clip.inS ?? 0).toFixed(2);
    $("insp-out").value = (clip.outS ?? 1).toFixed(2);
    $("insp-speed").value = (clip.speed ?? 1).toFixed(2);
    $("insp-gain").value = (clip.gainDb ?? 0).toFixed(0);
    $("insp-muted").checked = Boolean(clip.muted);

    const tr = clip.transform || { opacity: 1, scale: 1, x: 0, y: 0, rotation: 0 };
    $("insp-op").value = tr.opacity ?? 1;
    $("insp-scale").value = tr.scale ?? 1;
    $("insp-x").value = tr.x ?? 0;
    $("insp-y").value = tr.y ?? 0;
    $("insp-rot").value = tr.rotation ?? 0;

    $("insp-anim").value = clip.anim || "slide-up";
    $("insp-fade-in").value = (clip.fadeInS ?? 0.60).toFixed(2);
    $("insp-fade-out").value = (clip.fadeOutS ?? 0.55).toFixed(2);

    const gr = clip.grade || {};
    $("insp-lut-preset").value = gr.lutPath?.includes("golden-hour") ? "golden-hour"
      : gr.lutPath?.includes("nordic") ? "nordic-slate"
      : gr.lutPath?.includes("noir") ? "noir-bw"
      : gr.lutPath?.includes("kodak") ? "kodak-2383" : "";
    $("insp-contrast").value = gr.contrast ?? 1.0;
    $("insp-sat").value = gr.saturation ?? 1.0;
    $("insp-exp").value = gr.exposure ?? 0.0;
    $("insp-vig").value = gr.vignette ?? 0.0;
  }

  function trackListForProject() {
    const p = state.view?.project;
    const extraV = (p?.tracks?.video || []).slice().reverse();
    const extraA = p?.tracks?.audio || [];
    return [...extraV, "V3", "V2", "VB", "V1", "VU", "A1", "A2", "A3", ...extraA];
  }

  function renderTimeline() {
    const grid = $("timeline-grid");
    const dur = Math.max(totalDuration() + 4, 20);
    const laneWidth = Math.ceil(dur * state.pxPerSec);
    grid.style.width = `${130 + laneWidth}px`;

    // Keep corner & ruler-bar, rebuild rows
    const corner = $("ruler-bar").previousElementSibling;
    const ruler = $("ruler-bar");
    grid.innerHTML = "";
    grid.appendChild(corner);
    grid.appendChild(ruler);

    ruler.innerHTML = "";
    const stepS = state.pxPerSec >= 100 ? 1 : 2;
    for (let s = 0; s <= dur; s += stepS) {
      const tick = document.createElement("div");
      tick.className = "ruler-tick";
      tick.style.left = `${s * state.pxPerSec}px`;
      tick.textContent = `${s}s`;
      ruler.appendChild(tick);
    }
    for (const m of state.view?.markers || []) {
      const pin = document.createElement("div");
      pin.className = "ruler-marker";
      pin.style.left = `${m.atS * state.pxPerSec}px`;
      pin.title = m.label || "İşaretçi";
      ruler.appendChild(pin);
    }

    const st = state.view?.project?.trackState || {};
    const hiddenSet = new Set(st.hidden || []);
    const mutedSet = new Set(st.muted || []);
    const soloSet = new Set(st.solo || []);
    const clips = state.view?.project?.clips || [];

    for (const tid of trackListForProject()) {
      const isAudio = tid.startsWith("A");
      const hdr = document.createElement("div");
      hdr.className = "track-header";
      hdr.innerHTML = `
        <span class="track-id">${tid === "VU" ? "V0" : tid}</span>
        <div class="track-toggles">
          ${!isAudio ? `<button class="btn-hide ${hiddenSet.has(tid) ? "on" : ""}" title="Gizle">👁</button>` : ""}
          ${isAudio ? `<button class="btn-mute ${mutedSet.has(tid) ? "on" : ""}" title="Sessiz">M</button>` : ""}
          ${isAudio ? `<button class="btn-solo ${soloSet.has(tid) ? "on" : ""}" title="Solo">S</button>` : ""}
        </div>
      `;
      if (!isAudio) {
        hdr.querySelector(".btn-hide").onclick = () => call("setTrack", tid, { hidden: !hiddenSet.has(tid) });
      } else {
        hdr.querySelector(".btn-mute").onclick = () => call("setTrack", tid, { muted: !mutedSet.has(tid) });
        hdr.querySelector(".btn-solo").onclick = () => call("setTrack", tid, { solo: !soloSet.has(tid) });
      }

      const lane = document.createElement("div");
      lane.className = "track-lane";

      for (const c of clips.filter((x) => x.track === tid)) {
        const spd = c.speed || 1;
        const lenS = Math.max(0.1, (c.outS - c.inS) / spd);
        const blk = document.createElement("div");
        const kindCls = isAudio ? "audio" : tid === "V1" ? "video" : "overlay";
        blk.className = `clip-block ${kindCls}${state.selectedClipId === c.id ? " selected" : ""}`;
        blk.style.left = `${c.atS * state.pxPerSec}px`;
        blk.style.width = `${Math.max(18, lenS * state.pxPerSec)}px`;

        if (isAudio) {
          const canvas = document.createElement("canvas");
          canvas.className = "clip-wave";
          canvas.width = 240;
          canvas.height = 36;
          blk.appendChild(canvas);
          ensurePeaks(c.asset).then((peaks) => {
            if (!peaks.length) return;
            const ctx = canvas.getContext("2d");
            ctx.clearRect(0, 0, canvas.width, canvas.height);
            ctx.fillStyle = "#4ad295";
            const bw = canvas.width / peaks.length;
            peaks.forEach((v, idx) => {
              const h = Math.max(2, v * canvas.height * 0.85);
              ctx.fillRect(idx * bw, (canvas.height - h) / 2, Math.max(1, bw - 1), h);
            });
          });
        }

        const lbl = document.createElement("span");
        lbl.className = "clip-label";
        lbl.textContent = `${c.label || c.id}${spd !== 1 ? ` (${spd}x)` : ""}`;
        blk.appendChild(lbl);

        const hL = document.createElement("div");
        hL.className = "clip-handle left";
        const hR = document.createElement("div");
        hR.className = "clip-handle right";
        blk.appendChild(hL);
        blk.appendChild(hR);

        const startTrim = (side, ev) => {
          ev.stopPropagation();
          state.selectedClipId = c.id;
          renderInspector();
          const startX = ev.clientX;
          const origAt = c.atS;
          const origIn = c.inS;
          const origOut = c.outS;
          let trimmed = false;
          const onMove = (me) => {
            const dxS = (me.clientX - startX) / state.pxPerSec;
            if (Math.abs(me.clientX - startX) > 2) trimmed = true;
            if (!trimmed) return;
            if (side === "left") {
              const delta = Math.max(-origIn, Math.min(dxS * spd, origOut - origIn - 0.1));
              const nextAt = Math.max(0, origAt + delta / spd);
              const nextLen = (origOut - (origIn + delta)) / spd;
              blk.style.left = `${nextAt * state.pxPerSec}px`;
              blk.style.width = `${Math.max(18, nextLen * state.pxPerSec)}px`;
            } else {
              const nextOut = Math.max(origIn + 0.15, origOut + dxS * spd);
              blk.style.width = `${Math.max(18, ((nextOut - origIn) / spd) * state.pxPerSec)}px`;
            }
          };
          const onUp = (ue) => {
            window.removeEventListener("mousemove", onMove);
            window.removeEventListener("mouseup", onUp);
            if (!trimmed) return;
            const dxS = (ue.clientX - startX) / state.pxPerSec;
            if (side === "left") {
              const delta = Math.max(-origIn, Math.min(dxS * spd, origOut - origIn - 0.1));
              call("trimClip", c.id, Number((origIn + delta).toFixed(3)), Number(origOut.toFixed(3)), Number(Math.max(0, origAt + delta / spd).toFixed(3)));
            } else {
              const nextOut = Math.max(origIn + 0.15, origOut + dxS * spd);
              call("trimClip", c.id, Number(origIn.toFixed(3)), Number(nextOut.toFixed(3)), Number(origAt.toFixed(3)));
            }
          };
          window.addEventListener("mousemove", onMove);
          window.addEventListener("mouseup", onUp);
        };
        hL.onmousedown = (ev) => startTrim("left", ev);
        hR.onmousedown = (ev) => startTrim("right", ev);

        blk.onmousedown = (ev) => {
          ev.stopPropagation();
          state.selectedClipId = c.id;
          renderInspector();
          document.querySelectorAll(".clip-block").forEach((el) => el.classList.remove("selected"));
          blk.classList.add("selected");

          const startX = ev.clientX;
          const origAt = c.atS;
          let moved = false;
          const onMove = (me) => {
            const dx = me.clientX - startX;
            if (Math.abs(dx) > 3) moved = true;
            if (moved) {
              const nextAt = Math.max(0, origAt + dx / state.pxPerSec);
              blk.style.left = `${nextAt * state.pxPerSec}px`;
            }
          };
          const onUp = (ue) => {
            window.removeEventListener("mousemove", onMove);
            window.removeEventListener("mouseup", onUp);
            if (moved) {
              const nextAt = Math.max(0, origAt + (ue.clientX - startX) / state.pxPerSec);
              call("moveClip", c.id, Number(nextAt.toFixed(3)));
            }
          };
          window.addEventListener("mousemove", onMove);
          window.addEventListener("mouseup", onUp);
        };

        lane.appendChild(blk);
      }

      grid.appendChild(hdr);
      grid.appendChild(lane);
    }

    const ph = document.createElement("div");
    ph.className = "playhead-line";
    ph.style.left = `${130 + state.playheadS * state.pxPerSec}px`;
    grid.appendChild(ph);
  }

  // --- Static Catalogs & Start Screen ---
  async function refreshStartScreen() {
    const [recent, hw] = await Promise.all([
      openframe.invoke("recentProjects").catch(() => []),
      openframe.invoke("hardwareEncoder").catch(() => null),
    ]);

    const hwBadge = $("hw-badge");
    if (hw && hw.available) {
      hwBadge.textContent = `GPU: ${hw.h264 || hw.hevc}`;
    } else {
      hwBadge.textContent = "Kodlayıcı: libx264";
    }

    const ul = $("recent-list");
    ul.innerHTML = recent.length ? "" : `<li class="hint-text">Henüz açılmış proje yok.</li>`;
    for (const r of recent) {
      const li = document.createElement("li");
      li.className = "recent-item";
      li.innerHTML = `
        <div style="min-width:0;cursor:pointer">
          <div><strong>${r.name}</strong></div>
          <div class="r-path">${r.file}</div>
        </div>
        <button class="btn-xs">Kaldır</button>
      `;
      li.firstElementChild.onclick = () => openProjectPath(r.file);
      li.querySelector("button").onclick = async () => {
        await call("forgetRecent", r.file);
        refreshStartScreen();
      };
      ul.appendChild(li);
    }
  }

  async function loadCatalogs() {
    const [styles, captions, sounds, titlePresets, fonts] = await Promise.all([
      openframe.invoke("styles").catch(() => []),
      openframe.invoke("captionLooks").catch(() => []),
      openframe.invoke("searchSounds", "").catch(() => []),
      openframe.invoke("titlePresets").catch(() => []),
      openframe.invoke("fontsList").catch(() => []),
    ]);

    state.styles = styles || [];
    state.captionLooks = captions || [];
    state.sounds = Array.isArray(sounds) ? sounds : (sounds?.sounds || []);
    state.titlePresets = titlePresets || [];
    state.fonts = fonts || [];

    // Populate style categories
    const cats = [...new Set(state.styles.map((s) => s.category))].sort();
    const sel = $("style-cat");
    sel.innerHTML = `<option value="">Tüm Kategoriler (${state.styles.length})</option>`;
    for (const c of cats) {
      const o = document.createElement("option");
      o.value = c;
      o.textContent = c;
      sel.appendChild(o);
    }
    renderStyles();
    renderCaptionLooks();
    renderLibraryLists();
    renderSoundsCatalog();
  }

  function renderStyles() {
    const q = ($("style-search").value || "").trim().toLowerCase();
    const cat = $("style-cat").value;
    const filtered = state.styles.filter((s) => {
      if (cat && s.category !== cat) return false;
      if (q && !s.id.toLowerCase().includes(q) && !s.category.toLowerCase().includes(q)) return false;
      return true;
    });
    const box = $("styles-list");
    box.innerHTML = "";
    for (const s of filtered.slice(0, 60)) {
      const el = document.createElement("div");
      el.className = "style-card";
      el.innerHTML = `<strong>${s.id}</strong><span>${s.category} • ${s.palette}</span>`;
      box.appendChild(el);
    }
  }

  function renderCaptionLooks() {
    const box = $("captions-list");
    box.innerHTML = "";
    for (const l of state.captionLooks) {
      const el = document.createElement("div");
      el.className = "cap-card";
      el.style.background = l.colors?.box || "#181d2a";
      el.style.color = l.colors?.text || "#ffffff";
      el.innerHTML = `
        <strong>${l.name?.tr || l.id}</strong>
        <span style="color:${l.colors?.accent || "#e69156"};font-weight:700">Örnek Vurgu</span>
      `;
      box.appendChild(el);
    }
  }

  function renderLibraryLists() {
    const tpUl = $("title-presets-list");
    tpUl.innerHTML = state.titlePresets.length ? "" : `<li class="hint-text">Önayar yok.</li>`;
    for (const p of state.titlePresets) {
      const li = document.createElement("li");
      li.className = "compact-item";
      li.innerHTML = `<span>${p.name}</span><button class="btn-xs">Sil</button>`;
      li.querySelector("button").onclick = async () => {
        await call("removeTitlePreset", p.id);
        loadCatalogs();
      };
      tpUl.appendChild(li);
    }

    const fUl = $("fonts-list");
    fUl.innerHTML = state.fonts.length ? "" : `<li class="hint-text">Özel font eklenmedi.</li>`;
    for (const f of state.fonts) {
      const li = document.createElement("li");
      li.className = "compact-item";
      li.innerHTML = `<span>${f.family}</span><button class="btn-xs">Sil</button>`;
      li.querySelector("button").onclick = async () => {
        await call("fontsRemove", f.id);
        loadCatalogs();
      };
      fUl.appendChild(li);
    }

    const sUl = $("sounds-list");
    sUl.innerHTML = state.sounds.length ? "" : `<li class="hint-text">Dahili ses bulunamadı.</li>`;
    for (const s of state.sounds.slice(0, 20)) {
      const li = document.createElement("li");
      li.className = "compact-item";
      li.innerHTML = `<span>♪ ${s.name}</span><span class="muted">${s.category}</span>`;
      sUl.appendChild(li);
    }
  }

  // --- Actions ---
  async function openProjectPath(path) {
    const view = await call("open", path);
    if (view) renderView(view);
  }

  async function openSettingsModal() {
    const [settings, providers, mcp] = await Promise.all([
      call("settingsGet"),
      call("providers"),
      call("mcpState"),
    ]);
    $("set-lang").value = settings.lang || "auto";
    $("set-cache").value = settings.cacheGB || 20;
    const pSel = $("set-provider");
    pSel.innerHTML = "";
    for (const p of providers) {
      const o = document.createElement("option");
      o.value = p.id;
      o.textContent = p.displayName || p.id;
      pSel.appendChild(o);
    }
    pSel.value = settings.provider || "auto";
    $("set-model").value = settings.model || "";

    $("mcp-enabled").checked = Boolean(mcp.enabled);
    $("mcp-port").textContent = mcp.running ? `${mcp.port} (Aktif)` : String(mcp.port || "—");
    $("mcp-url").textContent = mcp.url || "—";
    $("mcp-config-text").value = mcp.configs?.claudeDesktop || "";

    const keyName = $("key-name").value;
    const has = await openframe.invoke("hasKey", keyName).catch(() => false);
    $("key-status").textContent = has ? "✓ Keychain'de kayıtlı anahtar var" : "Kayıtlı anahtar yok";

    $("modal-settings").classList.remove("hidden");
  }

  // --- Event Subscriptions ---
  openframe.onEvent((ev) => {
    if (!ev) return;
    if (ev.type === "changed") {
      const v = store.apply(ev);
      if (v) renderView(v);
    } else if (ev.type === "home") {
      setPlaying(false);
      renderView(null);
    } else if (ev.type === "fileMenu") {
      if (ev.action === "new") $("btn-start-new").click();
      else if (ev.action === "open") $("btn-start-open").click();
      else if (ev.action === "save") $("btn-save").click();
      else if (ev.action === "saveAs") $("btn-save-as").click();
      else if (ev.action === "close") call("closeProject");
    } else if (ev.type === "mirror") {
      state.mirrorOpen = Boolean(ev.open);
    } else if (ev.type === "editMenu") {
      if (ev.command === "undo") call("undo");
      else if (ev.command === "redo") call("redo");
      else if (ev.command === "razor") $("btn-razor").click();
    }
  });

  // --- Wire UI Controls ---
  document.querySelectorAll(".tabs").forEach((bar) => {
    bar.querySelectorAll(".tab").forEach((btn) => {
      btn.onclick = () => {
        bar.querySelectorAll(".tab").forEach((b) => b.classList.remove("active"));
        btn.classList.add("active");
        const pane = bar.parentElement;
        pane.querySelectorAll(".tab-panel").forEach((p) => p.classList.remove("active"));
        pane.querySelector(`#tab-${btn.dataset.tab}`).classList.add("active");
      };
    });
  });

  document.querySelectorAll(".modal-close").forEach((btn) => {
    btn.onclick = () => $(btn.dataset.close).classList.add("hidden");
  });

  $("btn-start-new").onclick = async () => {
    const view = await call("create");
    if (view) renderView(view);
  };
  $("btn-start-open").onclick = async () => {
    const view = await call("open");
    if (view) renderView(view);
  };
  $("btn-start-demo").onclick = async () => {
    const view = await call("openDemo");
    if (view) {
      state.playheadS = 0;
      renderView(view);
      showToast("Örnek Showcase projesi yüklendi");
    }
  };

  $("btn-home").onclick = () => call("closeProject");
  $("btn-save").onclick = async () => {
    await call("save");
    showToast("Proje kaydedildi");
  };
  $("btn-save-as").onclick = () => call("saveAs");
  $("btn-undo").onclick = () => call("undo");
  $("btn-redo").onclick = () => call("redo");

  $("btn-history").onclick = () => {
    const ul = $("history-list");
    const steps = state.view?.steps || [];
    const now = state.view?.stepNow ?? 0;
    ul.innerHTML = "";
    steps.forEach((lbl, idx) => {
      const li = document.createElement("li");
      li.className = `compact-item${idx === now ? " active" : ""}`;
      li.style.cursor = "pointer";
      li.innerHTML = `<span>${idx + 1}. ${lbl}</span><span>${idx === now ? "Şu an" : ""}</span>`;
      li.onclick = async () => {
        await call("goToStep", idx);
        $("modal-history").classList.add("hidden");
      };
      ul.appendChild(li);
    });
    $("modal-history").classList.remove("hidden");
  };

  $("seq-select").onchange = (e) => call("openSequence", e.target.value);
  $("btn-seq-new").onclick = async () => {
    const n = `Sekans ${(state.view?.sequences?.length || 1) + 1}`;
    await call("newSequence", n);
  };
  $("btn-seq-rename").onclick = async () => {
    const cur = (state.view?.sequences || []).find((s) => s.open);
    if (!cur) return;
    const next = prompt("Yeni sekans adı:", cur.name);
    if (next && next.trim()) await call("renameSequence", cur.id, next.trim());
  };
  $("btn-seq-del").onclick = () => {
    const cur = (state.view?.sequences || []).find((s) => s.open);
    if (cur) call("deleteSequence", cur.id);
  };

  $("format-preset").onchange = (e) => {
    const [w, h] = e.target.value.split("x").map(Number);
    const fps = Number($("proj-fps").value || 30);
    call("setShape", w, h, fps);
  };
  $("btn-apply-shape").onclick = async () => {
    const w = Number($("proj-w").value);
    const h = Number($("proj-h").value);
    const fps = Number($("proj-fps").value);
    await call("setShape", w, h, fps);
    const guidesOn = $("proj-guides-on").checked;
    await call("setGuides", guidesOn ? { x: [Math.round(w / 3), Math.round((w * 2) / 3)], y: [Math.round(h / 3), Math.round((h * 2) / 3)] } : { x: [], y: [] });
    showToast("Proje biçimi güncellendi");
  };

  $("btn-import-media").onclick = async () => {
    const files = await call("chooseFiles");
    for (const f of files || []) {
      await call("addMedia", f, true);
    }
  };

  $("style-search").oninput = renderStyles;
  $("style-cat").onchange = renderStyles;

  $("btn-add-title-preset").onclick = async () => {
    const name = prompt("Başlık önayar adı:", "Başlık Stili");
    if (name && name.trim()) {
      await call("saveTitlePreset", name.trim(), { kind: "headline", color: "#ffffff" });
      loadCatalogs();
    }
  };
  $("btn-add-font").onclick = async () => {
    await call("fontsAdd");
    loadCatalogs();
  };

  // Transport controls
  $("btn-play").onclick = () => setPlaying(!state.playing);
  $("btn-jump-start").onclick = () => seekTo(0);
  $("btn-step-back").onclick = () => seekTo(state.playheadS - 1 / 30);
  $("btn-step-fwd").onclick = () => seekTo(state.playheadS + 1 / 30);
  $("btn-loop").onclick = () => {
    state.loop = !state.loop;
    $("btn-loop").style.borderColor = state.loop ? "var(--accent)" : "var(--border)";
  };
  $("master-vol").oninput = () => {
    const v = Number($("master-vol").value);
    $("stage-audio").volume = v;
    $("stage-voice").volume = v;
  };

  $("btn-razor").onclick = () => call("razor", Number(state.playheadS.toFixed(3)), state.selectedClipId);
  $("btn-add-marker").onclick = () => call("addMarker", Number(state.playheadS.toFixed(3)), "İşaretçi", "#e69156");
  $("btn-marker-here").onclick = () => $("btn-add-marker").click();
  $("btn-close-gaps").onclick = () => call("closeAllGaps");

  // Clip Inspector apply/delete
  $("btn-apply-clip").onclick = async () => {
    const id = state.selectedClipId;
    if (!id) return;
    await call("trimClip", id, Number($("insp-in").value), Number($("insp-out").value), Number($("insp-at").value));
    await call("setClipSpeed", id, Number($("insp-speed").value));
    await call("setClipGain", id, Number($("insp-gain").value));
    await call("setClipsMuted", [id], $("insp-muted").checked);
    await call("setClipTransform", id, {
      opacity: Number($("insp-op").value),
      scale: Number($("insp-scale").value),
      x: Number($("insp-x").value),
      y: Number($("insp-y").value),
      rotation: Number($("insp-rot").value),
      crop: { left: 0, right: 0, top: 0, bottom: 0 },
    });
    await call("setClipFades", id, Number($("insp-fade-in").value), Number($("insp-fade-out").value), $("insp-anim").value);
    const preset = $("insp-lut-preset").value;
    let lutPath = null;
    if (preset) {
      const lutRes = await call("gradeCube", preset);
      lutPath = lutRes?.path || null;
    }
    await call("setGrade", id, {
      exposure: Number($("insp-exp").value),
      contrast: Number($("insp-contrast").value),
      saturation: Number($("insp-sat").value),
      temperature: colorWheels.warmth || 0,
      shadows: colorWheels.shadows || 0,
      midtones: colorWheels.midtones || 0,
      highlights: colorWheels.highlights || 0,
      vignette: Number($("insp-vig").value),
      lutPath,
    });
    showToast("Klip, animasyon ve renk ayarları uygulandı");
  };

  // Studio AI / Beat / DSP / SRT Tools
  $("btn-ai-send").onclick = async () => {
    const prompt = ($("ai-prompt").value || "").trim();
    if (!prompt) return;
    $("ai-reply").textContent = "Düşünülüyor & uygulanıyor...";
    const res = await call("assistantRun", prompt);
    const count = (res?.applied || []).length;
    $("ai-reply").textContent = `${res?.reply || "Tamamlandı."}${count ? ` (${count} MCP aracı uygulandı)` : ""}`;
  };
  $("btn-find-beats").onclick = async () => {
    const beats = await call("findBeats", null, 1.1, true);
    showToast(`${(beats || []).length} ritim işareti eklendi`);
  };
  $("btn-dsp-duck").onclick = async () => {
    await call("setTrackFx", "A2", { highpassHz: 35, lowDb: 1.5, highDb: 1.0, compress: true });
    await call("setDucking", { enabled: true, triggerTrack: "A2", targetTrack: "A1", thresholdDb: -26, ratio: 4.0, attackMs: 25, releaseMs: 320 });
    showToast("Ses DSP + Sidechain Ducking etkinleştirildi");
  };
  $("btn-export-srt").onclick = async () => {
    const res = await call("exportSubtitles", "srt");
    showToast(`${res.count || 0} altyazı satırı .srt üretildi`);
  };
  $("btn-missing-check").onclick = async () => {
    const m = await call("missingMedia");
    showToast(m.length ? `${m.length} eksik medya bulundu` : "Tüm medya dosyaları doğrulandı ✓");
  };
  $("btn-del-clip").onclick = async () => {
    if (!state.selectedClipId) return;
    await call("removeClip", state.selectedClipId);
    state.selectedClipId = null;
  };

  // Timeline scrub & zoom & tracks
  $("ruler-bar").onmousedown = (e) => {
    const rect = $("ruler-bar").getBoundingClientRect();
    const scrub = (ev) => {
      const x = Math.max(0, ev.clientX - rect.left);
      seekTo(x / state.pxPerSec);
    };
    scrub(e);
    const up = () => {
      window.removeEventListener("mousemove", scrub);
      window.removeEventListener("mouseup", up);
    };
    window.addEventListener("mousemove", scrub);
    window.addEventListener("mouseup", up);
  };
  $("tl-zoom").oninput = (e) => {
    state.pxPerSec = Number(e.target.value);
    renderTimeline();
    updatePlayheadUI();
  };
  $("btn-add-vtrack").onclick = () => call("addTrack", "video");
  $("btn-add-atrack").onclick = () => call("addTrack", "audio");

  // Export Modal
  $("btn-export-open").onclick = () => {
    const curFile = state.view?.file || "";
    const defaultOut = curFile ? curFile.replace(/\.opn$/i, "_export.mp4") : "";
    if (!$("exp-path").value && defaultOut) $("exp-path").value = defaultOut;
    $("exp-status").classList.add("hidden");
    $("btn-exp-reveal").classList.add("hidden");
    $("btn-exp-open").classList.add("hidden");
    $("modal-export").classList.remove("hidden");
  };
  $("btn-exp-browse").onclick = async () => {
    const p = await call("chooseExportPath", `${state.view?.projectName || "export"}.mp4`);
    if (p) $("exp-path").value = p;
  };
  $("btn-exp-run").onclick = async () => {
    const outPath = $("exp-path").value;
    if (!outPath) return showToast("Lütfen çıktı dosyası seçin");
    const mode = $("exp-codec").value;
    const xfade = Number($("exp-xfade").value);
    const abitrate = $("exp-abitrate").value;
    const status = $("exp-status");
    status.textContent = "FFmpeg ile dışa aktarılıyor...";
    status.classList.remove("hidden");
    $("btn-exp-run").disabled = true;
    try {
      const res = await call("export", {
        outputPath: outPath,
        codec: mode === "hevc" ? "hevc_videotoolbox" : mode === "x264" ? "libx264" : "h264_videotoolbox",
        useHardware: mode !== "x264",
        audioBitrate: abitrate,
        crossfadeS: xfade,
      });
      state.lastExportPath = res.path;
      status.textContent = `✓ Tamamlandı: ${res.path} (${(res.bytes / 1048576).toFixed(2)} MB, GPU=${res.hardware})`;
      $("btn-exp-reveal").classList.remove("hidden");
      $("btn-exp-open").classList.remove("hidden");
    } finally {
      $("btn-exp-run").disabled = false;
    }
  };
  $("btn-exp-reveal").onclick = () => state.lastExportPath && call("revealExport", state.lastExportPath);
  $("btn-exp-open").onclick = () => state.lastExportPath && call("openInPlayer", state.lastExportPath);

  // Settings & MCP Modal
  $("btn-settings").onclick = openSettingsModal;
  $("btn-save-settings").onclick = async () => {
    await call("settingsSet", {
      lang: $("set-lang").value,
      cacheGB: Number($("set-cache").value),
      provider: $("set-provider").value,
      model: $("set-model").value,
    });
    showToast("Ayarlar kaydedildi");
  };
  $("key-name").onchange = async () => {
    const has = await openframe.invoke("hasKey", $("key-name").value).catch(() => false);
    $("key-status").textContent = has ? "✓ Keychain'de kayıtlı anahtar var" : "Kayıtlı anahtar yok";
  };
  $("btn-key-save").onclick = async () => {
    const val = $("key-value").value.trim();
    if (!val) return;
    await call("setKey", $("key-name").value, val);
    $("key-value").value = "";
    $("key-status").textContent = "✓ Keychain'e kaydedildi";
  };
  $("btn-key-del").onclick = async () => {
    await call("deleteKey", $("key-name").value);
    $("key-status").textContent = "Anahtar silindi";
  };
  $("mcp-enabled").onchange = async () => {
    const mcp = await call("mcpSet", $("mcp-enabled").checked);
    $("mcp-config-text").value = mcp.configs?.claudeDesktop || "";
  };
  $("btn-mcp-renew").onclick = async () => {
    const mcp = await call("mcpRenewToken");
    $("mcp-config-text").value = mcp.configs?.claudeDesktop || "";
    showToast("MCP token yenilendi");
  };

  // Keyboard shortcuts
  window.addEventListener("keydown", (e) => {
    if (["INPUT", "SELECT", "TEXTAREA"].includes(document.activeElement?.tagName)) return;
    if (e.code === "Space" && state.view) {
      e.preventDefault();
      setPlaying(!state.playing);
    } else if (e.key === "b" || e.key === "B") {
      if (state.view) $("btn-razor").click();
    } else if (e.key === "m" || e.key === "M") {
      if (state.view) $("btn-add-marker").click();
    } else if (e.code === "Home" && state.view) {
      seekTo(0);
    } else if (e.code === "ArrowLeft" && state.view) {
      seekTo(state.playheadS - 1 / 30);
    } else if (e.code === "ArrowRight" && state.view) {
      seekTo(state.playheadS + 1 / 30);
    }
  });

  // --- Extended Parity Studio Features, Color Wheels, Sounds, Transcript & Multi-Window ---
  const selectedWordIndices = new Set();
  const colorWheels = { shadows: 0, midtones: 0, highlights: 0, warmth: 0 };

  function renderSoundsCatalog() {
    const box = $("sounds-catalog");
    if (!box) return;
    const q = ($("sound-search")?.value || "").trim().toLowerCase();
    const list = (state.sounds || []).filter((s) =>
      !q || (s.name || "").toLowerCase().includes(q) || (s.category || "").toLowerCase().includes(q) || (s.id || "").toLowerCase().includes(q)
    );
    box.innerHTML = list.length ? "" : `<p class="hint-text">Eşleşen dahili ses yok.</p>`;
    for (const s of list.slice(0, 60)) {
      const row = document.createElement("div");
      row.className = "sound-row";
      row.innerHTML = `<span title="${s.category}">♪ ${s.name}</span><div class="sound-row-actions"><button class="btn-xs btn-prv">▶</button><button class="btn-xs btn-add">+ A3</button></div>`;
      row.querySelector(".btn-prv").onclick = async () => {
        const u = await openframe.invoke("soundPreview", s.id).catch(() => null);
        if (u) { const a = new Audio(u); a.play().catch(() => {}); }
      };
      row.querySelector(".btn-add").onclick = async () => {
        await call("placeSound", s.id, Number(state.playheadS.toFixed(2)));
        showToast(`${s.name} A3 kanalına eklendi`);
      };
      box.appendChild(row);
    }
  }

  function renderTranscriptChips(words) {
    const box = $("transcript-chips");
    if (!box) return;
    if (!words || !words.length) {
      box.innerHTML = `<span class="hint-text">Deşifre boş. 'Deşifre Et' ile ses analizi başlatın.</span>`;
      return;
    }
    box.innerHTML = "";
    words.forEach((w, idx) => {
      const sp = document.createElement("span");
      sp.className = `word-chip${selectedWordIndices.has(idx) ? " selected" : ""}`;
      sp.textContent = w.text;
      sp.title = `${(w.startS ?? 0).toFixed(2)}s - ${(w.endS ?? 0).toFixed(2)}s`;
      sp.onclick = (e) => {
        if (e.shiftKey || e.metaKey) {
          if (selectedWordIndices.has(idx)) selectedWordIndices.delete(idx);
          else selectedWordIndices.add(idx);
          sp.classList.toggle("selected");
        } else {
          selectedWordIndices.clear();
          selectedWordIndices.add(idx);
          renderTranscriptChips(words);
          seekTo(w.startS ?? 0);
        }
      };
      box.appendChild(sp);
    });
  }

  function initColorWheels() {
    [["wheel-lift", "shadows", "#4a90e2"], ["wheel-gamma", "midtones", "#e69156"], ["wheel-gain", "highlights", "#f5d078"]].forEach(([id, key, col]) => {
      const cvs = $(id);
      if (!cvs) return;
      const draw = (dx = 0, dy = 0) => {
        const ctx = cvs.getContext("2d");
        const r = cvs.width / 2;
        ctx.clearRect(0, 0, cvs.width, cvs.height);
        const grad = ctx.createRadialGradient(r, r, 4, r, r, r);
        grad.addColorStop(0, "#1c2333");
        grad.addColorStop(1, "#0d121c");
        ctx.fillStyle = grad;
        ctx.beginPath(); ctx.arc(r, r, r - 2, 0, Math.PI * 2); ctx.fill();
        ctx.strokeStyle = "rgba(255,255,255,0.12)"; ctx.beginPath(); ctx.moveTo(r, 4); ctx.lineTo(r, cvs.height - 4); ctx.moveTo(4, r); ctx.lineTo(cvs.width - 4, r); ctx.stroke();
        ctx.fillStyle = col;
        ctx.beginPath(); ctx.arc(r + dx * (r - 8), r - dy * (r - 8), 5, 0, Math.PI * 2); ctx.fill();
      };
      draw(0, 0);
      cvs.onmousedown = (ev) => {
        const update = (me) => {
          const rect = cvs.getBoundingClientRect();
          const dx = Math.max(-1, Math.min(1, ((me.clientX - rect.left) / rect.width) * 2 - 1));
          const dy = Math.max(-1, Math.min(1, 1 - ((me.clientY - rect.top) / rect.height) * 2));
          colorWheels[key] = Number((dy * 0.35).toFixed(3));
          colorWheels.warmth = Number((dx * 0.4).toFixed(3));
          draw(dx, dy);
        };
        update(ev);
        const up = () => { window.removeEventListener("mousemove", update); window.removeEventListener("mouseup", up); };
        window.addEventListener("mousemove", update);
        window.addEventListener("mouseup", up);
      };
    });
  }

  $("sound-search") && ($("sound-search").oninput = renderSoundsCatalog);
  $("btn-sfx-whoosh") && ($("btn-sfx-whoosh").onclick = () => call("makeSound", "whoosh", 0.9, Number(state.playheadS.toFixed(2))));
  $("btn-sfx-boom") && ($("btn-sfx-boom").onclick = () => call("makeSound", "boom", 1.5, Number(state.playheadS.toFixed(2))));
  $("btn-hf-animate") && ($("btn-hf-animate").onclick = async () => {
    const title = ($("hf-title").value || "SON IŞIK").trim();
    const recipe = $("hf-recipe").value || "callout-list";
    await call("animate", title, "Openframe HyperFrames", recipe, Number(state.playheadS.toFixed(2)));
    showToast("HyperFrame kartı V2 kanalına eklendi");
  });
  $("btn-transcribe") && ($("btn-transcribe").onclick = async () => {
    showToast("Ses deşifre ediliyor...");
    const words = await call("transcribe", null, "tr");
    renderTranscriptChips(words);
    showToast(`${(words || []).length} sözcük/konuşma aralığı çıkarıldı`);
  });
  $("btn-cut-fillers") && ($("btn-cut-fillers").onclick = async () => {
    const words = state.view?.transcript || [];
    const fillers = await call("cutFillers", words, "tr");
    showToast(`${(fillers || []).length} dolgu kelimesi bulundu`);
  });
  $("btn-remove-words") && ($("btn-remove-words").onclick = async () => {
    if (!selectedWordIndices.size) return showToast("Önce kelimeleri seçin");
    await call("removeWords", [...selectedWordIndices]);
    selectedWordIndices.clear();
    renderTranscriptChips(state.view?.transcript || []);
    showToast("Seçili sözcük aralıkları EDL'den çıkarıldı");
  });
  $("btn-retakes") && ($("btn-retakes").onclick = async () => {
    const retakes = await call("chooseTake");
    showToast(`${(retakes || []).length} tekrar alım tespit edildi`);
  });
  $("btn-translate") && ($("btn-translate").onclick = async () => {
    const res = await call("translate", $("tr-target-lang").value);
    showToast(`${(res || []).length} satır çevrildi`);
  });
  $("btn-dub") && ($("btn-dub").onclick = async () => {
    const res = await call("dub", $("tr-target-lang").value);
    showToast(`Dublaj üretildi: ${res?.durationS?.toFixed(1) || ""}s`);
  });
  $("btn-tts-add") && ($("btn-tts-add").onclick = async () => {
    const txt = ($("tts-text").value || "").trim();
    if (!txt) return showToast("Seslendirme metni yazın");
    const res = await call("speakText", txt, null, "tr", Number(state.playheadS.toFixed(2)));
    showToast(`A1 seslendirme eklendi (${(res?.durationS || 1).toFixed(1)}s)`);
  });
  $("btn-cap-import") && ($("btn-cap-import").onclick = async () => {
    const n = await call("importCaptionsFile");
    if (n) showToast(`${n} altyazı yüklendi`);
  });
  $("btn-cap-vtt") && ($("btn-cap-vtt").onclick = async () => {
    const res = await call("exportSubtitles", "vtt");
    showToast(`${res.count || 0} satır .VTT üretildi`);
  });
  $("cap-max-words") && ($("cap-max-words").onchange = () => call("setCaptionMaxWords", Number($("cap-max-words").value)));
  $("btn-mc-follow") && ($("btn-mc-follow").onclick = async () => {
    const sw = await call("followSpeakers");
    showToast(`${(sw || []).length} konuşmacı geçişi oluşturuldu`);
  });
  $("btn-mc-sync") && ($("btn-mc-sync").onclick = async () => {
    const r = await call("matchRecordings");
    showToast(`Ses gecikme tahmini: ${(r?.delayS || 0).toFixed(3)}s`);
  });
  $("cam-layout") && ($("cam-layout").onchange = () => call("setCameraLayout", $("cam-layout").value));
  $("btn-screen-zoom") && ($("btn-screen-zoom").onclick = async () => {
    const z = await call("findScreenZoom");
    showToast(`${(z || []).length} akıllı ekran zoom noktası eklendi`);
  });
  $("btn-speed-waits") && ($("btn-speed-waits").onclick = async () => {
    const w = await call("speedUpWaits", null, 1.0);
    showToast(`${(w || []).length} sessiz bekleme aralığı tespit edildi`);
  });
  $("btn-open-mirror") && ($("btn-open-mirror").onclick = () => {
    state.mirrorOpen = true;
    call("openMirror");
  });
  $("btn-open-recbar") && ($("btn-open-recbar").onclick = () => call("openRecbar"));
  $("btn-ai-grade") && ($("btn-ai-grade").onclick = () => state.selectedClipId && call("aiGrade", state.selectedClipId));
  $("btn-clip-stabilize") && ($("btn-clip-stabilize").onclick = () => state.selectedClipId && call("setClipStabilize", state.selectedClipId, true));
  $("btn-face-blur") && ($("btn-face-blur").onclick = async () => {
    if (!state.selectedClipId) return;
    await call("addBlur", state.selectedClipId);
    showToast("Yüz/Bölge bulanıklaştırma eklendi");
  });
  $("btn-person-mask") && ($("btn-person-mask").onclick = async () => {
    const r = await call("findPerson");
    showToast(r?.ok ? "Kişi segmentasyon maskesi üretildi ✓" : "Maske üretilemedi");
  });
  $("btn-suggest-broll") && ($("btn-suggest-broll").onclick = async () => {
    const list = await call("suggestBroll");
    showToast(`${(list || []).length} B-Roll önerisi hazırlandı`);
  });
  $("btn-find-shorts") && ($("btn-find-shorts").onclick = async () => {
    const list = await call("findShorts");
    showToast(`${(list || []).length} dikey Shorts adayı bulundu`);
  });
  $("btn-gate-auto") && ($("btn-gate-auto").onclick = async () => {
    const r = await call("gateAutoDb");
    showToast(`Önerilen Noise Gate: ${r?.gateDb?.toFixed(1) || -36} dB`);
  });
  $("btn-tl-ripple") && ($("btn-tl-ripple").onclick = () => state.selectedClipId && call("rippleDelete", state.selectedClipId));
  $("btn-tl-reverse") && ($("btn-tl-reverse").onclick = () => state.selectedClipId && call("reverseClips", [state.selectedClipId], true));
  $("btn-tl-freeze") && ($("btn-tl-freeze").onclick = () => state.selectedClipId && call("freezeFrame", state.selectedClipId, Number(state.playheadS.toFixed(2)), 1.5));
  $("btn-tl-xfade") && ($("btn-tl-xfade").onclick = () => state.selectedClipId && call("setTransition", state.selectedClipId, "fade", 0.45));
  $("btn-tl-nest") && ($("btn-tl-nest").onclick = () => state.selectedClipId && call("nestSequence", "Alt Sekans", [state.selectedClipId]));
  $("btn-exp-gif") && ($("btn-exp-gif").onclick = async () => {
    const res = await call("gif");
    if (res?.outputPath) showToast(`GIF üretildi: ${res.outputPath}`);
  });
  $("btn-exp-cover") && ($("btn-exp-cover").onclick = async () => {
    const res = await call("cover", Number(state.playheadS.toFixed(2)));
    if (res?.coverPath) showToast(`Kapak PNG kaydedildi`);
  });

  // Secondary Window Boot (#mirror / #recbar)
  if (location.hash === "#mirror") {
    $("app").classList.add("hidden");
    $("mirror-shell").classList.remove("hidden");
    const mv = $("mirror-video");
    const mhud = $("mirror-hud");
    openframe.onEvent((ev) => {
      if (!ev) return;
      if (ev.type === "mirrorClock" && ev.clock) {
        const c = ev.clock;
        mhud.textContent = fmtTime(c.t || 0);
        if (c.asset) {
          const url = mediaUrl(c.asset);
          if (mv.dataset.src !== url) {
            mv.dataset.src = url;
            mv.src = url;
            mv.load();
          }
          if (mv.readyState >= 1 && Math.abs((mv.currentTime || 0) - (c.mediaTime || 0)) > 0.12) {
            try { mv.currentTime = c.mediaTime || 0; } catch (_) {}
          }
          if (c.playing && mv.paused) mv.play().catch(() => {});
          if (!c.playing && !mv.paused) mv.pause();
        }
      } else if (ev.type === "changed" && ev.parts?.["project.clips"]) {
        const v1 = ev.parts["project.clips"].find((c) => c.track === "V1");
        if (v1 && !mv.dataset.src) {
          const u = mediaUrl(v1.asset);
          mv.dataset.src = u;
          mv.src = u;
        }
      }
    });
    return;
  }
  if (location.hash === "#recbar") {
    $("app").classList.add("hidden");
    $("recbar-shell").classList.remove("hidden");
    let recording = false;
    let recInterval = null;
    openframe.invoke("recorderSources").then((devs) => {
      const vs = $("rec-video-src");
      const as = $("rec-audio-src");
      for (const d of devs || []) {
        const o = document.createElement("option");
        o.value = d.index;
        o.textContent = `[${d.index}] ${d.name}`;
        (d.kind === "video" ? vs : as).appendChild(o);
      }
    }).catch(() => {});
    $("btn-rec-toggle").onclick = async () => {
      if (!recording) {
        await openframe.invoke("recorderStart", $("rec-video-src").value || "0", $("rec-audio-src").value || "");
        recording = true;
        $("btn-rec-toggle").textContent = "■ Durdur";
        let sec = 0;
        recInterval = setInterval(() => {
          sec += 1;
          $("rec-timer").textContent = `${String(Math.floor(sec / 60)).padStart(2, "0")}:${String(sec % 60).padStart(2, "0")}`;
        }, 1000);
      } else {
        await openframe.invoke("recorderStop");
        recording = false;
        clearInterval(recInterval);
        $("btn-rec-toggle").textContent = "● Kaydet";
      }
    };
    return;
  }

  // Boot
  initColorWheels();
  refreshStartScreen();
  loadCatalogs();
})();
