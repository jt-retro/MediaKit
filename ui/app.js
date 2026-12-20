(() => {
  const { invoke, convertFileSrc } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;

  let activeTool = "trim";
  let ffReady = false;
  let lastResultPath = "";

  const $ = (id) => document.getElementById(id);
  const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (m) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[m]));
  const fmtSize = (b) => b < 1024 ? b + " B" : b < 1048576 ? (b / 1024).toFixed(1) + " KB" : b < 1073741824 ? (b / 1048576).toFixed(2) + " MB" : (b / 1073741824).toFixed(2) + " GB";
  const fmtTime = (s) => {
    s = Math.max(0, Number(s) || 0);
    const m = Math.floor(s / 60);
    const sec = (s % 60).toFixed(1).padStart(4, "0");
    return `${String(m).padStart(2, "0")}:${sec}`;
  };
  const fileNameOf = (p) => (p || "").split(/[\\/]/).pop() || "file";
  const fileStemOf = (p) => fileNameOf(p).replace(/\.[^.]+$/, "");
  const isImagePath = (p) => /\.(png|jpe?g|webp|bmp|gif|ico|jfif)$/i.test(p);
  const isAudioPath = (p) => /\.(mp3|wav|flac|ogg|m4a|aac|opus|wma)$/i.test(p);

  function toast(msg) {
    const rack = $("toastRack");
    const el = document.createElement("div");
    el.className = "toast";
    el.textContent = msg;
    rack.appendChild(el);
    setTimeout(() => el.remove(), 2600);
  }

  function setJob(show, pct = 0, label = "Processing...") {
    $("jobBar").classList.toggle("show", show);
    $("jobLabel").textContent = label;
    $("jobPct").textContent = `${Math.round(pct)}%`;
    $("jobFill").style.width = `${Math.max(0, Math.min(100, pct))}%`;
  }

  function showResult(res) {
    lastResultPath = res.output_path || "";
    const diff = res.original_size > 0
      ? ` (${fmtSize(res.original_size)} → ${fmtSize(res.size)})`
      : ` (${fmtSize(res.size)})`;
    $("resultMsg").textContent = `${res.message}: ${res.filename}${diff}`;
    $("resultBar").classList.add("show");
  }

  $("btnResReveal").onclick = () => { if (lastResultPath) invoke("reveal_file", { path: lastResultPath }); };
  $("btnResClose").onclick = () => $("resultBar").classList.remove("show");

  // ==================== NAVIGATION & CONFIG ====================
  function switchTool(tool) {
    activeTool = tool;
    document.querySelectorAll("#navList .nav-btn").forEach((b) => b.classList.toggle("active", b.dataset.tool === tool));
    document.querySelectorAll(".tool-page").forEach((p) => p.classList.toggle("active", p.id === "page-" + tool));
  }
  $("navList").addEventListener("click", (e) => {
    const b = e.target.closest("[data-tool]");
    if (b) switchTool(b.dataset.tool);
  });

  function updateFfUI(st) {
    ffReady = !!(st && st.ready);
    $("ffDot").classList.toggle("ok", ffReady);
    $("ffText").textContent = ffReady ? `FFmpeg Ready (${st.source})` : "Setup FFmpeg";
    $("ffBanner").classList.toggle("show", !ffReady);
  }

  async function refreshConfig() {
    try {
      const cfg = await invoke("get_app_config");
      updateFfUI(cfg.ffmpeg);
      $("outDirPath").textContent = cfg.output_dir;
      $("outDirPath").title = cfg.output_dir;
    } catch {}
  }

  async function triggerDownloadFfmpeg() {
    $("btnDownloadFf").disabled = true;
    setJob(true, 1, "Starting FFmpeg download...");
    try {
      const st = await invoke("download_ffmpeg");
      updateFfUI(st);
      toast("Portable FFmpeg installed!");
    } catch (e) {
      toast("FFmpeg download failed: " + e);
    } finally {
      setJob(false);
      $("btnDownloadFf").disabled = false;
    }
  }
  $("btnDownloadFf").onclick = triggerDownloadFfmpeg;
  $("btnFfStatus").onclick = () => { if (!ffReady) triggerDownloadFfmpeg(); else toast("FFmpeg is ready"); };
  $("btnOpenOut").onclick = () => invoke("open_output_dir");
  $("btnChangeOut").onclick = async () => {
    const p = await invoke("pick_output_dir");
    if (p) {
      $("outDirPath").textContent = p;
      $("outDirPath").title = p;
      toast("Output folder updated");
    }
  };

  listen("ffmpeg-download-progress", (ev) => {
    const d = ev.payload || {};
    setJob(true, d.pct || 0, d.label || "Downloading FFmpeg...");
  });
  listen("job-progress", (ev) => {
    const d = ev.payload || {};
    setJob(true, d.pct || 0, d.label || "Processing...");
  });

  // ==================== REUSABLE DUAL-HANDLE TIMELINE ====================
  function bindTimeline(opts) {
    const { track, range, playhead, handleIn, handleOut, media, onChange } = opts;
    const state = { duration: 0, start: 0, end: 0 };

    function render() {
      const d = state.duration || 1;
      const p1 = (state.start / d) * 100;
      const p2 = (state.end / d) * 100;
      range.style.left = p1 + "%";
      range.style.width = Math.max(0, p2 - p1) + "%";
      handleIn.style.left = p1 + "%";
      handleOut.style.left = p2 + "%";
      const cur = (media.currentTime || 0) / d * 100;
      playhead.style.left = Math.min(100, Math.max(0, cur)) + "%";
      if (onChange) onChange(state);
    }

    function fracFromEvent(e) {
      const r = track.getBoundingClientRect();
      return Math.max(0, Math.min(1, (e.clientX - r.left) / Math.max(1, r.width)));
    }

    let dragging = null;
    handleIn.addEventListener("pointerdown", (e) => { e.stopPropagation(); dragging = "in"; handleIn.setPointerCapture(e.pointerId); });
    handleOut.addEventListener("pointerdown", (e) => { e.stopPropagation(); dragging = "out"; handleOut.setPointerCapture(e.pointerId); });
    track.addEventListener("pointerdown", (e) => {
      if (e.target === handleIn || e.target === handleOut) return;
      dragging = "scrub";
      track.setPointerCapture(e.pointerId);
      const t = fracFromEvent(e) * state.duration;
      media.currentTime = t;
      render();
    });

    const onMove = (e) => {
      if (!dragging || !state.duration) return;
      const t = fracFromEvent(e) * state.duration;
      if (dragging === "in") {
        state.start = Math.min(t, Math.max(0, state.end - 0.1));
        media.currentTime = state.start;
      } else if (dragging === "out") {
        state.end = Math.max(t, Math.min(state.duration, state.start + 0.1));
        media.currentTime = state.end;
      } else if (dragging === "scrub") {
        media.currentTime = t;
      }
      render();
    };
    const onUp = () => { dragging = null; };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);

    media.addEventListener("timeupdate", () => {
      if (state.end > 0 && !media.paused && media.currentTime >= state.end) {
        media.currentTime = state.start;
      }
      render();
    });

    return {
      state,
      setDuration(dur) {
        state.duration = dur || 0;
        state.start = 0;
        state.end = dur || 0;
        render();
      },
      setRange(s, e) {
        state.start = Math.max(0, Math.min(s, state.duration));
        state.end = Math.max(state.start + 0.1, Math.min(e, state.duration));
        render();
      },
      render,
    };
  }

  // ==================== REUSABLE VISUAL CROP BOX ====================
  function bindCropBox(overlay, box, onUpdate) {
    // Normalized [0..1] box coordinates
    const rect = { x: 0.1, y: 0.1, w: 0.8, h: 0.8, aspect: 0 };

    function render() {
      box.style.left = (rect.x * 100) + "%";
      box.style.top = (rect.y * 100) + "%";
      box.style.width = (rect.w * 100) + "%";
      box.style.height = (rect.h * 100) + "%";
      if (onUpdate) onUpdate(rect);
    }

    function applyAspect(ar) {
      rect.aspect = ar;
      if (ar > 0) {
        const ow = overlay.clientWidth || 1;
        const oh = overlay.clientHeight || 1;
        const pxW = rect.w * ow;
        const pxH = pxW / ar;
        if (pxH <= oh) {
          rect.h = pxH / oh;
        } else {
          rect.h = 0.85;
          rect.w = Math.min(0.95, (rect.h * oh * ar) / ow);
        }
        rect.x = Math.max(0, Math.min(1 - rect.w, (1 - rect.w) / 2));
        rect.y = Math.max(0, Math.min(1 - rect.h, (1 - rect.h) / 2));
      }
      render();
    }

    let mode = null, startX = 0, startY = 0, orig = null;
    box.addEventListener("pointerdown", (e) => {
      e.stopPropagation();
      mode = e.target.dataset.h || "move";
      startX = e.clientX;
      startY = e.clientY;
      orig = { ...rect };
      box.setPointerCapture(e.pointerId);
    });
    window.addEventListener("pointermove", (e) => {
      if (!mode || !orig) return;
      const ow = Math.max(1, overlay.clientWidth);
      const oh = Math.max(1, overlay.clientHeight);
      const dx = (e.clientX - startX) / ow;
      const dy = (e.clientY - startY) / oh;

      if (mode === "move") {
        rect.x = Math.max(0, Math.min(1 - orig.w, orig.x + dx));
        rect.y = Math.max(0, Math.min(1 - orig.h, orig.y + dy));
      } else {
        let nx = orig.x, ny = orig.y, nw = orig.w, nh = orig.h;
        if (mode.includes("e")) nw = Math.max(0.08, Math.min(1 - orig.x, orig.w + dx));
        if (mode.includes("s")) nh = Math.max(0.08, Math.min(1 - orig.y, orig.h + dy));
        if (mode.includes("w")) {
          const maxDx = orig.w - 0.08;
          const clamped = Math.max(-orig.x, Math.min(maxDx, dx));
          nx = orig.x + clamped; nw = orig.w - clamped;
        }
        if (mode.includes("n")) {
          const maxDy = orig.h - 0.08;
          const clamped = Math.max(-orig.y, Math.min(maxDy, dy));
          ny = orig.y + clamped; nh = orig.h - clamped;
        }
        if (rect.aspect > 0) {
          nh = ((nw * ow) / rect.aspect) / oh;
          if (ny + nh > 1) {
            nh = 1 - ny;
            nw = ((nh * oh) * rect.aspect) / ow;
          }
        }
        rect.x = nx; rect.y = ny; rect.w = nw; rect.h = nh;
      }
      render();
    });
    window.addEventListener("pointerup", () => { mode = null; });

    return { rect, render, applyAspect };
  }

  // ==================== 1. VIDEO TRIM & CROP ====================
  let trimPath = "", trimInfo = null, trimRot = 0, trimFlipH = false, trimFlipV = false;
  const trimVid = $("trimVideo");
  const trimTl = bindTimeline({
    track: $("trimTrack"), range: $("trimRange"), playhead: $("trimPlayhead"),
    handleIn: $("trimHandleIn"), handleOut: $("trimHandleOut"), media: trimVid,
    onChange(s) {
      $("trimTimeCur").textContent = fmtTime(trimVid.currentTime);
      $("trimTimeSel").textContent = `${fmtTime(s.start)} – ${fmtTime(s.end)} (${(s.end - s.start).toFixed(1)}s)`;
    },
  });
  const trimCrop = bindCropBox($("trimCropOverlay"), $("trimCropBox"), (r) => {
    if (!trimInfo || !$("chkTrimCrop").checked) { $("trimCropDims").textContent = "Full frame"; return; }
    const cw = Math.round(r.w * trimInfo.width);
    const ch = Math.round(r.h * trimInfo.height);
    $("trimCropDims").textContent = `Crop: ${cw} × ${ch} px`;
  });

  async function loadTrimVideo(path) {
    trimPath = path;
    trimRot = 0; trimFlipH = false; trimFlipV = false;
    updateTrimTransformLbl();
    $("trimEmpty").style.display = "none";
    $("trimStageWrap").classList.add("show");
    $("trimTimeline").classList.add("show");
    $("btnTrimExport").disabled = false;
    $("btnTrimToGif").style.display = "inline-flex";
    $("btnTrimToDiscord").style.display = "inline-flex";
    trimVid.src = convertFileSrc(path);
    trimVid.load();
    try {
      trimInfo = await invoke("probe_media", { path });
      $("trimMeta").style.display = "inline-block";
      $("trimMeta").textContent = `${trimInfo.width}×${trimInfo.height} · ${fmtSize(trimInfo.size)} · ${trimInfo.fps || 30}fps`;
    } catch { trimInfo = null; }
  }
  trimVid.addEventListener("loadedmetadata", () => {
    trimTl.setDuration(trimVid.duration || (trimInfo?.duration || 0));
    if (!trimInfo) trimInfo = { width: trimVid.videoWidth, height: trimVid.videoHeight, duration: trimVid.duration, size: 0 };
    trimCrop.render();
  });

  function updateTrimTransformLbl() {
    const parts = [`${trimRot}°`];
    if (trimFlipH) parts.push("Flip H");
    if (trimFlipV) parts.push("Flip V");
    $("trimTransformLbl").textContent = parts.join(" · ");
    trimVid.style.transform = `rotate(${trimRot}deg) scaleX(${trimFlipH ? -1 : 1}) scaleY(${trimFlipV ? -1 : 1})`;
  }

  const pickTrim = async () => {
    const list = await invoke("pick_files", { title: "Open Video", multi: false, filterKind: "video" });
    if (list[0]) loadTrimVideo(list[0]);
  };
  $("btnTrimOpen").onclick = pickTrim;
  $("trimEmpty").onclick = pickTrim;
  $("btnTrimPlay").onclick = () => { if (trimVid.paused) { trimVid.play(); $("btnTrimPlay").textContent = "Pause"; } else { trimVid.pause(); $("btnTrimPlay").textContent = "Play"; } };
  trimVid.addEventListener("pause", () => $("btnTrimPlay").textContent = "Play");
  trimVid.addEventListener("play", () => $("btnTrimPlay").textContent = "Pause");
  $("btnTrimSetIn").onclick = () => trimTl.setRange(trimVid.currentTime, trimTl.state.end);
  $("btnTrimSetOut").onclick = () => trimTl.setRange(trimTl.state.start, trimVid.currentTime);
  $("btnTrimResetRange").onclick = () => trimTl.setRange(0, trimTl.state.duration);
  $("chkTrimCrop").onchange = () => {
    const on = $("chkTrimCrop").checked;
    $("trimCropOverlay").classList.toggle("show", on);
    trimCrop.render();
  };
  $("trimAspectGrid").addEventListener("click", (e) => {
    const b = e.target.closest("[data-ar]");
    if (!b) return;
    document.querySelectorAll("#trimAspectGrid .chip").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    $("chkTrimCrop").checked = true;
    $("trimCropOverlay").classList.add("show");
    trimCrop.applyAspect(parseFloat(b.dataset.ar) || 0);
  });
  $("btnTrimRot").onclick = () => { trimRot = (trimRot + 90) % 360; updateTrimTransformLbl(); };
  $("btnTrimFlipH").onclick = () => { trimFlipH = !trimFlipH; updateTrimTransformLbl(); };
  $("btnTrimFlipV").onclick = () => { trimFlipV = !trimFlipV; updateTrimTransformLbl(); };
  $("trimSpeed").oninput = () => {
    const v = parseFloat($("trimSpeed").value);
    $("trimSpeedVal").textContent = v.toFixed(2).replace(/\.00$/, ".0") + "x";
    trimVid.playbackRate = v;
  };
  $("btnTrimToGif").onclick = () => {
    if (!trimPath) return;
    switchTool("gif");
    loadGifVideo(trimPath, trimTl.state.start, trimTl.state.end);
  };
  $("btnTrimToDiscord").onclick = () => {
    if (!trimPath) return;
    switchTool("discord");
    loadDiscordVideo(trimPath, trimTl.state.start, trimTl.state.end);
  };
  $("btnTrimExport").onclick = async () => {
    if (!trimPath) return;
    const useCrop = $("chkTrimCrop").checked && trimInfo && trimInfo.width > 0;
    const req = {
      input_path: trimPath,
      start: trimTl.state.start,
      end: trimTl.state.end,
      fast_copy: $("chkTrimFast").checked,
      crop_x: useCrop ? Math.round(trimCrop.rect.x * trimInfo.width) : null,
      crop_y: useCrop ? Math.round(trimCrop.rect.y * trimInfo.height) : null,
      crop_w: useCrop ? Math.round(trimCrop.rect.w * trimInfo.width) : null,
      crop_h: useCrop ? Math.round(trimCrop.rect.h * trimInfo.height) : null,
      rotate: trimRot,
      flip_h: trimFlipH,
      flip_v: trimFlipV,
      mute: $("chkTrimMute").checked,
      speed: parseFloat($("trimSpeed").value) || 1.0,
      crf: parseInt($("trimCrf").value, 10) || 22,
      output_ext: $("trimExt").value,
    };
    $("btnTrimExport").disabled = true;
    setJob(true, 2, "Starting video export...");
    try {
      const res = await invoke("run_trim_crop", { req });
      showResult(res);
      toast("Video exported!");
    } catch (e) { toast("Export error: " + e); }
    finally { setJob(false); $("btnTrimExport").disabled = false; }
  };

  // ==================== 2. GIF MAKER ====================
  let gifMode = "video", gifVidPath = "", gifWidth = 480, gifImgs = [];
  const gifVid = $("gifVideo");
  const gifTl = bindTimeline({
    track: $("gifTrack"), range: $("gifRange"), playhead: $("gifPlayhead"),
    handleIn: $("gifHandleIn"), handleOut: $("gifHandleOut"), media: gifVid,
    onChange(s) { $("gifTimeSel").textContent = `${fmtTime(s.start)} – ${fmtTime(s.end)} (${(s.end - s.start).toFixed(1)}s)`; },
  });

  function setGifMode(m) {
    gifMode = m;
    document.querySelectorAll("#gifModeSeg .seg-btn").forEach((b) => b.classList.toggle("active", b.dataset.gm === m));
    $("gifVidOpts").style.display = m === "video" ? "flex" : "none";
    $("gifImgOpts").style.display = m === "images" ? "flex" : "none";
    $("gifImgStrip").style.display = m === "images" && gifImgs.length ? "flex" : "none";
    $("gifTimeline").classList.toggle("show", m === "video" && !!gifVidPath);
    $("gifStageWrap").classList.toggle("show", m === "video" && !!gifVidPath);
    $("gifResultStage").classList.remove("show");
    $("gifEmpty").style.display = (m === "video" ? !gifVidPath : !gifImgs.length) ? "flex" : "none";
    $("gifEmptyTitle").textContent = m === "video" ? "Drop a video to turn into a crisp GIF" : "Drop 2+ images to create an animated GIF";
    $("btnGifExport").disabled = m === "video" ? !gifVidPath : gifImgs.length < 2;
  }
  $("gifModeSeg").addEventListener("click", (e) => { const b = e.target.closest("[data-gm]"); if (b) setGifMode(b.dataset.gm); });

  let gifPendingRange = null;
  function loadGifVideo(path, s = null, e = null) {
    gifVidPath = path;
    gifPendingRange = (s !== null && e !== null) ? [s, e] : null;
    setGifMode("video");
    gifVid.src = convertFileSrc(path);
    gifVid.load();
  }
  gifVid.addEventListener("loadedmetadata", () => {
    gifTl.setDuration(gifVid.duration || 0);
    if (gifPendingRange) { gifTl.setRange(gifPendingRange[0], gifPendingRange[1]); gifPendingRange = null; }
  });

  function renderGifImgStrip() {
    const strip = $("gifImgStrip");
    strip.style.display = gifMode === "images" && gifImgs.length ? "flex" : "none";
    $("gifEmpty").style.display = gifMode === "images" && !gifImgs.length ? "flex" : "none";
    $("btnGifExport").disabled = gifMode === "images" ? gifImgs.length < 2 : !gifVidPath;
    strip.innerHTML = gifImgs.map((p, i) => `
      <div class="thumb-item" data-gi="${i}" title="${esc(fileNameOf(p))}">
        <img src="${convertFileSrc(p)}" />
        <button class="thumb-del" data-gdel="${i}">×</button>
      </div>
    `).join("");
  }
  $("gifImgStrip").addEventListener("click", (e) => {
    const del = e.target.closest("[data-gdel]");
    if (del) { gifImgs.splice(Number(del.dataset.gdel), 1); renderGifImgStrip(); }
  });

  const pickGif = async () => {
    if (gifMode === "video") {
      const list = await invoke("pick_files", { title: "Open Video for GIF", multi: false, filterKind: "video" });
      if (list[0]) loadGifVideo(list[0]);
    } else {
      const list = await invoke("pick_files", { title: "Select Images for GIF", multi: true, filterKind: "image" });
      if (list.length) { gifImgs.push(...list); renderGifImgStrip(); }
    }
  };
  $("btnGifOpen").onclick = pickGif;
  $("gifEmpty").onclick = pickGif;
  $("btnGifAddImgs").onclick = pickGif;
  $("btnGifPlay").onclick = () => { if (gifVid.paused) { gifVid.play(); $("btnGifPlay").textContent = "Pause"; } else { gifVid.pause(); $("btnGifPlay").textContent = "Play"; } };
  $("btnGifSetIn").onclick = () => gifTl.setRange(gifVid.currentTime, gifTl.state.end);
  $("btnGifSetOut").onclick = () => gifTl.setRange(gifTl.state.start, gifVid.currentTime);
  $("gifFps").oninput = () => $("gifFpsVal").textContent = $("gifFps").value + " fps";
  $("gifSpeed").oninput = () => $("gifSpeedVal").textContent = parseFloat($("gifSpeed").value).toFixed(2).replace(/\.00$/, ".0") + "x";
  $("gifDelay").oninput = () => $("gifDelayVal").textContent = $("gifDelay").value + " ms";
  $("gifImgW").oninput = () => $("gifImgWVal").textContent = $("gifImgW").value + " px";
  $("gifWidthGrid").addEventListener("click", (e) => {
    const b = e.target.closest("[data-gw]");
    if (!b) return;
    document.querySelectorAll("#gifWidthGrid .chip").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    gifWidth = parseInt(b.dataset.gw, 10) || 0;
  });

  $("btnGifExport").onclick = async () => {
    $("btnGifExport").disabled = true;
    setJob(true, 5, "Encoding GIF...");
    try {
      let res;
      if (gifMode === "video") {
        res = await invoke("run_video_to_gif", {
          req: {
            input_path: gifVidPath,
            start: gifTl.state.start,
            end: gifTl.state.end,
            fps: parseInt($("gifFps").value, 10) || 15,
            width: gifWidth,
            speed: parseFloat($("gifSpeed").value) || 1.0,
            reverse: $("chkGifReverse").checked,
            boomerang: $("chkGifBoomerang").checked,
            top_text: $("gifTopText").value,
            bottom_text: $("gifBottomText").value,
            crop_x: null, crop_y: null, crop_w: null, crop_h: null,
            max_mb: parseFloat($("gifMaxMb").value) || 0,
          },
        });
      } else {
        res = await invoke("run_images_to_gif", {
          req: {
            image_paths: gifImgs,
            delay_ms: parseInt($("gifDelay").value, 10) || 250,
            width: parseInt($("gifImgW").value, 10) || 540,
          },
        });
      }
      showResult(res);
      $("gifStageWrap").classList.remove("show");
      $("gifEmpty").style.display = "none";
      $("gifResultImg").src = convertFileSrc(res.output_path) + "?t=" + Date.now();
      $("gifResultStage").classList.add("show");
      toast("GIF ready!");
    } catch (e) { toast("GIF error: " + e); }
    finally { setJob(false); $("btnGifExport").disabled = false; }
  };

  // ==================== 3. DISCORD FIT (TARGET SIZE) ====================
  let dcPath = "", dcInfo = null, dcPendingRange = null;
  const dcVid = $("dcVideo");
  const dcTl = bindTimeline({
    track: $("dcTrack"), range: $("dcRange"), playhead: $("dcPlayhead"),
    handleIn: $("dcHandleIn"), handleOut: $("dcHandleOut"), media: dcVid,
    onChange(s) {
      $("dcTimeSel").textContent = `${fmtTime(s.start)} – ${fmtTime(s.end)} (${(s.end - s.start).toFixed(1)}s)`;
      updateDcEstimate();
    },
  });

  function updateDcEstimate() {
    if (!dcInfo) return;
    const dur = Math.max(0.5, (dcTl.state.end - dcTl.state.start) || dcInfo.duration || 1);
    const mb = parseFloat($("dcTargetMb").value) || 10;
    const kbps = ((mb * 1024 * 1024 * 0.93 * 8) / dur / 1000);
    const aud = $("chkDcMute").checked ? 0 : (kbps < 260 ? 48 : kbps < 650 ? 64 : kbps < 1800 ? 96 : 128);
    const vid = Math.max(80, Math.round(kbps - aud));
    const autoH = vid < 350 ? "360p" : vid < 850 ? "480p" : vid < 2200 ? "720p" : "1080p";
    const resLbl = $("dcMaxH").value === "0" ? `Auto (${autoH})` : $("dcMaxH").value + "p";
    $("dcEstimate").innerHTML = `
      <div>Original: <b>${fmtSize(dcInfo.size)}</b> · Clip: <b>${dur.toFixed(1)}s</b></div>
      <div>Video bitrate: <b>${vid} kbps</b> · Audio: <b>${aud ? aud + " kbps" : "Muted"}</b></div>
      <div>Output resolution: <b>${resLbl}</b> (2-pass H.264)</div>
    `;
  }

  async function loadDiscordVideo(path, s = null, e = null) {
    dcPath = path;
    dcPendingRange = (s !== null && e !== null) ? [s, e] : null;
    $("dcEmpty").style.display = "none";
    $("dcStageWrap").classList.add("show");
    $("dcTimeline").classList.add("show");
    $("btnDcExport").disabled = false;
    dcVid.src = convertFileSrc(path);
    dcVid.load();
    try {
      dcInfo = await invoke("probe_media", { path });
      $("dcMeta").style.display = "inline-block";
      $("dcMeta").textContent = `${dcInfo.width}×${dcInfo.height} · ${fmtSize(dcInfo.size)}`;
      updateDcEstimate();
    } catch { dcInfo = null; }
  }
  dcVid.addEventListener("loadedmetadata", () => {
    dcTl.setDuration(dcVid.duration || (dcInfo?.duration || 0));
    if (dcPendingRange) { dcTl.setRange(dcPendingRange[0], dcPendingRange[1]); dcPendingRange = null; }
    updateDcEstimate();
  });

  const pickDc = async () => {
    const list = await invoke("pick_files", { title: "Open Video for Discord Fit", multi: false, filterKind: "video" });
    if (list[0]) loadDiscordVideo(list[0]);
  };
  $("btnDcOpen").onclick = pickDc;
  $("dcEmpty").onclick = pickDc;
  $("dcPresets").addEventListener("click", (e) => {
    const b = e.target.closest("[data-mb]");
    if (!b) return;
    document.querySelectorAll("#dcPresets .discord-preset").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    $("dcTargetMb").value = b.dataset.mb;
    updateDcEstimate();
  });
  $("dcTargetMb").oninput = updateDcEstimate;
  $("dcMaxH").onchange = updateDcEstimate;
  $("chkDcMute").onchange = updateDcEstimate;

  $("btnDcExport").onclick = async () => {
    if (!dcPath) return;
    $("btnDcExport").disabled = true;
    setJob(true, 2, "Starting 2-pass compression...");
    try {
      const res = await invoke("run_discord_fit", {
        req: {
          input_path: dcPath,
          start: dcTl.state.start,
          end: dcTl.state.end,
          target_mb: parseFloat($("dcTargetMb").value) || 10,
          mute: $("chkDcMute").checked,
          max_height: parseInt($("dcMaxH").value, 10) || 0,
          fps: parseInt($("dcFps").value, 10) || 0,
        },
      });
      showResult(res);
      toast("Compressed for Discord!");
    } catch (e) { toast("Compression error: " + e); }
    finally { setJob(false); $("btnDcExport").disabled = false; }
  };

  // ==================== 4. AUDIO STUDIO ====================
  let audPath = "", audPeaks = [];
  const audEl = $("audPlayer");
  const audTl = bindTimeline({
    track: $("audTrack"), range: $("audRange"), playhead: $("audPlayhead"),
    handleIn: $("audHandleIn"), handleOut: $("audHandleOut"), media: audEl,
    onChange(s) {
      $("audTimeLbl").textContent = `${fmtTime(s.start)} – ${fmtTime(s.end)} (${(s.end - s.start).toFixed(1)}s)`;
      drawWaveform();
    },
  });

  function drawWaveform() {
    const c = $("audioWaveCanvas");
    const w = c.clientWidth || 700, h = c.clientHeight || 150;
    if (c.width !== w || c.height !== h) { c.width = w; c.height = h; }
    const ctx = c.getContext("2d");
    ctx.clearRect(0, 0, w, h);
    const dur = audTl.state.duration || 1;
    const x1 = (audTl.state.start / dur) * w;
    const x2 = (audTl.state.end / dur) * w;
    ctx.fillStyle = "rgba(88, 101, 242, 0.16)";
    ctx.fillRect(x1, 0, Math.max(0, x2 - x1), h);

    const bars = audPeaks.length || 140;
    const bw = w / bars;
    for (let i = 0; i < bars; i++) {
      const amp = audPeaks.length ? audPeaks[i] : (0.2 + 0.55 * Math.abs(Math.sin(i * 0.27) * Math.cos(i * 0.11)));
      const bh = Math.max(4, amp * (h * 0.84));
      const x = i * bw;
      const inside = x >= x1 && x <= x2;
      ctx.fillStyle = inside ? "#5865f2" : "#4e5058";
      ctx.fillRect(x + 1, (h - bh) / 2, Math.max(1.5, bw - 2), bh);
    }
    const px = ((audEl.currentTime || 0) / dur) * w;
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(px, 0, 2, h);
  }

  async function loadAudioFile(path) {
    audPath = path;
    audPeaks = [];
    $("audEmpty").style.display = "none";
    $("audWaveWrap").classList.add("show");
    $("audFileName").textContent = fileNameOf(path);
    $("btnAudExport").disabled = false;
    const src = convertFileSrc(path);
    audEl.src = src;
    audEl.load();
    try {
      const info = await invoke("probe_media", { path });
      $("audMeta").style.display = "inline-block";
      $("audMeta").textContent = `${fmtSize(info.size)} · ${info.audio_codec || "audio"}`;
      if (info.duration > 0) audTl.setDuration(info.duration);
    } catch {}
    // Decode waveform peaks asynchronously
    try {
      const resp = await fetch(src);
      const ab = await resp.arrayBuffer();
      const ac = new (window.AudioContext || window.webkitAudioContext)();
      const decoded = await ac.decodeAudioData(ab);
      const ch = decoded.getChannelData(0);
      const bars = 180;
      const step = Math.max(1, Math.floor(ch.length / bars));
      const peaks = [];
      for (let i = 0; i < bars; i++) {
        let max = 0;
        for (let j = 0; j < step; j += 8) {
          const v = Math.abs(ch[i * step + j] || 0);
          if (v > max) max = v;
        }
        peaks.push(max);
      }
      audPeaks = peaks;
      ac.close();
      drawWaveform();
    } catch { drawWaveform(); }
  }
  audEl.addEventListener("loadedmetadata", () => { if (audEl.duration) audTl.setDuration(audEl.duration); });

  const pickAud = async () => {
    const list = await invoke("pick_files", { title: "Open Audio or Video", multi: false, filterKind: "audio" });
    if (list[0]) loadAudioFile(list[0]);
  };
  $("btnAudOpen").onclick = pickAud;
  $("audEmpty").onclick = pickAud;
  $("btnAudPlay").onclick = () => { if (audEl.paused) { audEl.play(); $("btnAudPlay").textContent = "Pause"; } else { audEl.pause(); $("btnAudPlay").textContent = "Play"; } };
  audEl.addEventListener("pause", () => $("btnAudPlay").textContent = "Play");
  audEl.addEventListener("play", () => $("btnAudPlay").textContent = "Pause");
  $("btnAudSetIn").onclick = () => audTl.setRange(audEl.currentTime, audTl.state.end);
  $("btnAudSetOut").onclick = () => audTl.setRange(audTl.state.start, audEl.currentTime);
  $("audVol").oninput = () => $("audVolVal").textContent = ($("audVol").value > 0 ? "+" : "") + $("audVol").value + " dB";
  $("audFadeIn").oninput = () => $("audFadeInVal").textContent = parseFloat($("audFadeIn").value).toFixed(1) + " s";
  $("audFadeOut").oninput = () => $("audFadeOutVal").textContent = parseFloat($("audFadeOut").value).toFixed(1) + " s";
  $("audSpeed").oninput = () => $("audSpeedVal").textContent = parseFloat($("audSpeed").value).toFixed(1) + "x";

  $("btnAudExport").onclick = async () => {
    if (!audPath) return;
    $("btnAudExport").disabled = true;
    setJob(true, 10, "Exporting audio...");
    try {
      const res = await invoke("run_audio_trim", {
        req: {
          input_path: audPath,
          start: audTl.state.start,
          end: audTl.state.end,
          format: $("audFormat").value,
          bitrate_kbps: parseInt($("audBitrate").value, 10) || 192,
          volume_db: parseFloat($("audVol").value) || 0,
          fade_in: parseFloat($("audFadeIn").value) || 0,
          fade_out: parseFloat($("audFadeOut").value) || 0,
          speed: parseFloat($("audSpeed").value) || 1.0,
        },
      });
      showResult(res);
      toast("Audio exported!");
    } catch (e) { toast("Audio error: " + e); }
    finally { setJob(false); $("btnAudExport").disabled = false; }
  };

  // ==================== 5. PHOTO EDITOR ====================
  const phCanvas = $("phCanvas");
  const phCtx = phCanvas.getContext("2d");
  let phBaseCanvas = null, phName = "Photo", phHistory = [], phRedo = [];
  let phFx = { gray: false, sepia: false, invert: false };
  let phDrawTool = "none", phDrawColor = "#ef4444", phDrawing = false, phStart = null, phSnap = null;

  const phCrop = bindCropBox($("phCropOverlay"), $("phCropBox"));

  function pushPhHistory() {
    if (!phBaseCanvas) return;
    const snap = document.createElement("canvas");
    snap.width = phBaseCanvas.width; snap.height = phBaseCanvas.height;
    snap.getContext("2d").drawImage(phBaseCanvas, 0, 0);
    phHistory.push(snap);
    if (phHistory.length > 25) phHistory.shift();
    phRedo = [];
    updatePhUndoButtons();
  }
  function updatePhUndoButtons() {
    $("btnPhUndo").disabled = phHistory.length <= 1;
    $("btnPhRedo").disabled = phRedo.length === 0;
  }

  function renderPhoto() {
    if (!phBaseCanvas) return;
    const w = phBaseCanvas.width, h = phBaseCanvas.height;
    phCanvas.width = w; phCanvas.height = h;
    const br = $("sBright").value, ct = $("sCont").value, st = $("sSat").value;
    const warm = parseInt($("sWarm").value, 10);
    const bl = $("sBlur").value;
    const vig = parseInt($("sVig").value, 10);

    const f = [
      `brightness(${br}%)`,
      `contrast(${ct}%)`,
      `saturate(${st}%)`,
      bl > 0 ? `blur(${bl}px)` : "",
      phFx.gray ? "grayscale(100%)" : "",
      phFx.sepia ? "sepia(100%)" : "",
      phFx.invert ? "invert(100%)" : "",
    ].filter(Boolean).join(" ");

    phCtx.save();
    phCtx.clearRect(0, 0, w, h);
    phCtx.filter = f;
    phCtx.drawImage(phBaseCanvas, 0, 0);
    phCtx.filter = "none";

    if (warm !== 0) {
      phCtx.fillStyle = warm > 0 ? `rgba(255,140,40,${(warm / 250).toFixed(3)})` : `rgba(40,140,255,${(-warm / 250).toFixed(3)})`;
      phCtx.fillRect(0, 0, w, h);
    }
    if (vig > 0) {
      const g = phCtx.createRadialGradient(w / 2, h / 2, Math.min(w, h) * 0.25, w / 2, h / 2, Math.max(w, h) * 0.72);
      g.addColorStop(0, "rgba(0,0,0,0)");
      g.addColorStop(1, `rgba(0,0,0,${(vig / 115).toFixed(2)})`);
      phCtx.fillStyle = g;
      phCtx.fillRect(0, 0, w, h);
    }
    phCtx.restore();

    $("phMeta").style.display = "inline-block";
    $("phMeta").textContent = `${w} × ${h} px`;
    $("phResW").value = w;
    $("phResH").value = h;
  }

  function loadPhotoFromImage(img, name = "Photo") {
    phName = fileStemOf(name);
    phBaseCanvas = document.createElement("canvas");
    phBaseCanvas.width = img.naturalWidth || img.width;
    phBaseCanvas.height = img.naturalHeight || img.height;
    phBaseCanvas.getContext("2d").drawImage(img, 0, 0);
    phHistory = []; phRedo = [];
    resetPhotoSliders(false);
    pushPhHistory();
    $("phEmpty").style.display = "none";
    $("phCanvasStage").classList.add("show");
    $("btnPhCopy").disabled = false;
    $("btnPhSave").disabled = false;
    $("btnPhReset").disabled = false;
    renderPhoto();
  }

  function loadPhotoPath(path) {
    const img = new Image();
    img.crossOrigin = "anonymous";
    img.onload = () => loadPhotoFromImage(img, path);
    img.onerror = () => toast("Could not load image");
    img.src = convertFileSrc(path);
  }

  function resetPhotoSliders(doRender = true) {
    $("sBright").value = 100; $("vBright").textContent = "100%";
    $("sCont").value = 100; $("vCont").textContent = "100%";
    $("sSat").value = 100; $("vSat").textContent = "100%";
    $("sWarm").value = 0; $("vWarm").textContent = "0";
    $("sBlur").value = 0; $("vBlur").textContent = "0 px";
    $("sVig").value = 0; $("vVig").textContent = "0%";
    phFx = { gray: false, sepia: false, invert: false };
    $("btnFxGray").classList.remove("active");
    $("btnFxSepia").classList.remove("active");
    $("btnFxInvert").classList.remove("active");
    if (doRender) renderPhoto();
  }

  const pickPhoto = async () => {
    const list = await invoke("pick_files", { title: "Open Image", multi: false, filterKind: "image" });
    if (list[0]) loadPhotoPath(list[0]);
  };
  $("btnPhOpen").onclick = pickPhoto;
  $("phEmpty").onclick = pickPhoto;
  $("btnPhReset").onclick = () => {
    if (phHistory.length) {
      const first = phHistory[0];
      phBaseCanvas.width = first.width; phBaseCanvas.height = first.height;
      phBaseCanvas.getContext("2d").drawImage(first, 0, 0);
      phHistory = [first]; phRedo = [];
      updatePhUndoButtons();
    }
    resetPhotoSliders(true);
  };
  $("btnPhUndo").onclick = () => {
    if (phHistory.length <= 1) return;
    phRedo.push(phHistory.pop());
    const prev = phHistory[phHistory.length - 1];
    phBaseCanvas.width = prev.width; phBaseCanvas.height = prev.height;
    phBaseCanvas.getContext("2d").drawImage(prev, 0, 0);
    updatePhUndoButtons();
    renderPhoto();
  };
  $("btnPhRedo").onclick = () => {
    if (!phRedo.length) return;
    const next = phRedo.pop();
    phHistory.push(next);
    phBaseCanvas.width = next.width; phBaseCanvas.height = next.height;
    phBaseCanvas.getContext("2d").drawImage(next, 0, 0);
    updatePhUndoButtons();
    renderPhoto();
  };

  $("phTabSeg").addEventListener("click", (e) => {
    const b = e.target.closest("[data-pt]");
    if (!b) return;
    const t = b.dataset.pt;
    document.querySelectorAll("#phTabSeg .seg-btn").forEach((x) => x.classList.toggle("active", x === b));
    $("phTabAdjust").style.display = t === "adjust" ? "flex" : "none";
    $("phTabCrop").style.display = t === "crop" ? "flex" : "none";
    $("phTabDraw").style.display = t === "draw" ? "flex" : "none";
    $("phCropOverlay").classList.toggle("show", t === "crop" && !!phBaseCanvas);
    if (t === "crop") phCrop.render();
  });

  [["sBright", "vBright", "%"], ["sCont", "vCont", "%"], ["sSat", "vSat", "%"], ["sWarm", "vWarm", ""], ["sBlur", "vBlur", " px"], ["sVig", "vVig", "%"]].forEach(([sid, vid, unit]) => {
    $(sid).oninput = () => { $(vid).textContent = $(sid).value + unit; renderPhoto(); };
  });
  $("btnFxGray").onclick = () => { phFx.gray = !phFx.gray; $("btnFxGray").classList.toggle("active", phFx.gray); renderPhoto(); };
  $("btnFxSepia").onclick = () => { phFx.sepia = !phFx.sepia; $("btnFxSepia").classList.toggle("active", phFx.sepia); renderPhoto(); };
  $("btnFxInvert").onclick = () => { phFx.invert = !phFx.invert; $("btnFxInvert").classList.toggle("active", phFx.invert); renderPhoto(); };

  $("phAspectGrid").addEventListener("click", (e) => {
    const b = e.target.closest("[data-ar]");
    if (!b) return;
    document.querySelectorAll("#phAspectGrid .chip").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    phCrop.applyAspect(parseFloat(b.dataset.ar) || 0);
  });
  $("btnPhApplyCrop").onclick = () => {
    if (!phBaseCanvas) return;
    const r = phCrop.rect;
    const sx = Math.round(r.x * phBaseCanvas.width), sy = Math.round(r.y * phBaseCanvas.height);
    const sw = Math.max(8, Math.round(r.w * phBaseCanvas.width)), sh = Math.max(8, Math.round(r.h * phBaseCanvas.height));
    const tmp = document.createElement("canvas");
    tmp.width = sw; tmp.height = sh;
    tmp.getContext("2d").drawImage(phBaseCanvas, sx, sy, sw, sh, 0, 0, sw, sh);
    phBaseCanvas = tmp;
    pushPhHistory();
    renderPhoto();
    toast("Cropped");
  };

  function transformPhoto(fn) {
    if (!phBaseCanvas) return;
    phBaseCanvas = fn(phBaseCanvas);
    pushPhHistory();
    renderPhoto();
  }
  $("btnPhRot").onclick = () => transformPhoto((src) => {
    const c = document.createElement("canvas");
    c.width = src.height; c.height = src.width;
    const ctx = c.getContext("2d");
    ctx.translate(c.width / 2, c.height / 2); ctx.rotate(Math.PI / 2);
    ctx.drawImage(src, -src.width / 2, -src.height / 2);
    return c;
  });
  $("btnPhFlipH").onclick = () => transformPhoto((src) => {
    const c = document.createElement("canvas"); c.width = src.width; c.height = src.height;
    const ctx = c.getContext("2d"); ctx.translate(c.width, 0); ctx.scale(-1, 1); ctx.drawImage(src, 0, 0);
    return c;
  });
  $("btnPhFlipV").onclick = () => transformPhoto((src) => {
    const c = document.createElement("canvas"); c.width = src.width; c.height = src.height;
    const ctx = c.getContext("2d"); ctx.translate(0, c.height); ctx.scale(1, -1); ctx.drawImage(src, 0, 0);
    return c;
  });
  $("phResW").oninput = () => {
    if ($("chkPhLock").checked && phBaseCanvas) {
      const w = parseInt($("phResW").value, 10) || 1;
      $("phResH").value = Math.max(1, Math.round(w * (phBaseCanvas.height / phBaseCanvas.width)));
    }
  };
  $("phResH").oninput = () => {
    if ($("chkPhLock").checked && phBaseCanvas) {
      const h = parseInt($("phResH").value, 10) || 1;
      $("phResW").value = Math.max(1, Math.round(h * (phBaseCanvas.width / phBaseCanvas.height)));
    }
  };
  $("btnPhApplyResize").onclick = () => {
    const nw = Math.max(1, Math.min(8000, parseInt($("phResW").value, 10) || 1));
    const nh = Math.max(1, Math.min(8000, parseInt($("phResH").value, 10) || 1));
    transformPhoto((src) => {
      const c = document.createElement("canvas"); c.width = nw; c.height = nh;
      c.getContext("2d").drawImage(src, 0, 0, nw, nh);
      return c;
    });
    toast(`Resized to ${nw}×${nh}`);
  };

  // Photo Draw / Redact / Text
  $("phDrawTools").addEventListener("click", (e) => {
    const b = e.target.closest("[data-dt]");
    if (!b) return;
    document.querySelectorAll("#phDrawTools .chip").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    phDrawTool = b.dataset.dt;
    $("phTextRow").style.display = phDrawTool === "text" ? "flex" : "none";
    phCanvas.style.cursor = phDrawTool === "none" ? "default" : "crosshair";
  });
  $("phColors").addEventListener("click", (e) => {
    const b = e.target.closest("[data-c]");
    if (!b) return;
    document.querySelectorAll("#phColors .swatch").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    phDrawColor = b.dataset.c;
  });
  $("sDrawSize").oninput = () => $("vDrawSize").textContent = $("sDrawSize").value + " px";

  function canvasPt(e) {
    const r = phCanvas.getBoundingClientRect();
    return { x: (e.clientX - r.left) * (phCanvas.width / r.width), y: (e.clientY - r.top) * (phCanvas.height / r.height) };
  }
  function drawArrow(ctx, x1, y1, x2, y2, size, color) {
    const ang = Math.atan2(y2 - y1, x2 - x1);
    const head = Math.max(14, size * 3);
    ctx.strokeStyle = color; ctx.fillStyle = color; ctx.lineWidth = size; ctx.lineCap = "round";
    ctx.beginPath(); ctx.moveTo(x1, y1); ctx.lineTo(x2, y2); ctx.stroke();
    ctx.beginPath();
    ctx.moveTo(x2, y2);
    ctx.lineTo(x2 - head * Math.cos(ang - Math.PI / 6), y2 - head * Math.sin(ang - Math.PI / 6));
    ctx.lineTo(x2 - head * Math.cos(ang + Math.PI / 6), y2 - head * Math.sin(ang + Math.PI / 6));
    ctx.closePath(); ctx.fill();
  }
  function pixelateRect(ctx, x, y, w, h, block) {
    if (w < 2 || h < 2) return;
    const sw = Math.max(2, Math.round(w / block)), sh = Math.max(2, Math.round(h / block));
    const tmp = document.createElement("canvas");
    tmp.width = sw; tmp.height = sh;
    const tctx = tmp.getContext("2d");
    tctx.drawImage(ctx.canvas, x, y, w, h, 0, 0, sw, sh);
    ctx.save();
    ctx.imageSmoothingEnabled = false;
    ctx.drawImage(tmp, 0, 0, sw, sh, x, y, w, h);
    ctx.restore();
  }

  phCanvas.addEventListener("pointerdown", (e) => {
    if (!phBaseCanvas || phDrawTool === "none") return;
    const pt = canvasPt(e);
    const sz = parseInt($("sDrawSize").value, 10) || 8;
    const bctx = phBaseCanvas.getContext("2d");
    if (phDrawTool === "text") {
      const txt = $("phCaptionTxt").value.trim() || "Caption";
      const fs = Math.max(22, sz * 5);
      bctx.save();
      bctx.font = `800 ${fs}px Impact, "Segoe UI", sans-serif`;
      bctx.textAlign = "center"; bctx.textBaseline = "middle";
      bctx.lineWidth = Math.max(3, fs / 10); bctx.strokeStyle = "#000"; bctx.fillStyle = phDrawColor;
      bctx.strokeText(txt, pt.x, pt.y); bctx.fillText(txt, pt.x, pt.y);
      bctx.restore();
      pushPhHistory(); renderPhoto();
      return;
    }
    phDrawing = true;
    phStart = pt;
    phSnap = document.createElement("canvas");
    phSnap.width = phBaseCanvas.width; phSnap.height = phBaseCanvas.height;
    phSnap.getContext("2d").drawImage(phBaseCanvas, 0, 0);
    phCanvas.setPointerCapture(e.pointerId);
    if (phDrawTool === "brush") {
      bctx.beginPath(); bctx.moveTo(pt.x, pt.y);
      bctx.strokeStyle = phDrawColor; bctx.lineWidth = sz; bctx.lineCap = "round"; bctx.lineJoin = "round";
    }
  });
  phCanvas.addEventListener("pointermove", (e) => {
    if (!phDrawing || !phBaseCanvas) return;
    const pt = canvasPt(e);
    const sz = parseInt($("sDrawSize").value, 10) || 8;
    const bctx = phBaseCanvas.getContext("2d");
    if (phDrawTool === "brush") {
      bctx.lineTo(pt.x, pt.y); bctx.stroke();
      renderPhoto();
    } else {
      bctx.clearRect(0, 0, phBaseCanvas.width, phBaseCanvas.height);
      bctx.drawImage(phSnap, 0, 0);
      const x = Math.min(phStart.x, pt.x), y = Math.min(phStart.y, pt.y);
      const w = Math.abs(pt.x - phStart.x), h = Math.abs(pt.y - phStart.y);
      if (phDrawTool === "rect") {
        bctx.strokeStyle = phDrawColor; bctx.lineWidth = sz; bctx.strokeRect(x, y, w, h);
      } else if (phDrawTool === "arrow") {
        drawArrow(bctx, phStart.x, phStart.y, pt.x, pt.y, sz, phDrawColor);
      } else if (phDrawTool === "censor") {
        pixelateRect(bctx, x, y, w, h, Math.max(8, sz * 1.8));
      }
      renderPhoto();
    }
  });
  window.addEventListener("pointerup", () => {
    if (phDrawing) { phDrawing = false; pushPhHistory(); }
  });

  function exportCanvasDataUrl(canvas, fmt) {
    const mime = fmt === "jpg" ? "image/jpeg" : fmt === "webp" ? "image/webp" : "image/png";
    return canvas.toDataURL(mime, 0.92);
  }
  $("btnPhCopy").onclick = async () => {
    if (!phBaseCanvas) return;
    await invoke("copy_canvas_image", { dataB64: phCanvas.toDataURL("image/png") });
    toast("Copied image to clipboard");
  };
  $("btnPhSave").onclick = async () => {
    if (!phBaseCanvas) return;
    const ext = $("phFmt").value;
    const res = await invoke("save_canvas_image", {
      dataB64: exportCanvasDataUrl(phCanvas, ext),
      stem: phName + "_edited",
      ext,
      copyClipboard: false,
    });
    showResult(res);
    toast("Photo saved!");
  };

  // ==================== 6. COLLAGE MAKER ====================
  const colCanvas = $("colCanvas");
  const colCtx = colCanvas.getContext("2d");
  let colImgs = [], colLayout = "2x1", colAspect = 1, colBg = "#1e1f22", colSwapIdx = -1;

  const LAYOUTS = {
    "2x1": [[0, 0, 0.5, 1], [0.5, 0, 0.5, 1]],
    "1x2": [[0, 0, 1, 0.5], [0, 0.5, 1, 0.5]],
    "3x1": [[0, 0, 1/3, 1], [1/3, 0, 1/3, 1], [2/3, 0, 1/3, 1]],
    "1+2": [[0, 0, 0.5, 1], [0.5, 0, 0.5, 0.5], [0.5, 0.5, 0.5, 0.5]],
    "2+1": [[0, 0, 0.5, 0.5], [0, 0.5, 0.5, 0.5], [0.5, 0, 0.5, 1]],
    "2x2": [[0, 0, 0.5, 0.5], [0.5, 0, 0.5, 0.5], [0, 0.5, 0.5, 0.5], [0.5, 0.5, 0.5, 0.5]],
    "2x3": [[0,0,0.5,1/3],[0.5,0,0.5,1/3],[0,1/3,0.5,1/3],[0.5,1/3,0.5,1/3],[0,2/3,0.5,1/3],[0.5,2/3,0.5,1/3]],
    "3x3": [0,1,2].flatMap((r) => [0,1,2].map((c) => [c/3, r/3, 1/3, 1/3])),
    "bento": [[0, 0, 0.6, 0.6], [0.6, 0, 0.4, 0.35], [0.6, 0.35, 0.4, 0.65], [0, 0.6, 0.3, 0.4], [0.3, 0.6, 0.3, 0.4]],
  };

  function roundedRectPath(ctx, x, y, w, h, r) {
    r = Math.min(r, w / 2, h / 2);
    ctx.beginPath();
    ctx.moveTo(x + r, y);
    ctx.arcTo(x + w, y, x + w, y + h, r);
    ctx.arcTo(x + w, y + h, x, y + h, r);
    ctx.arcTo(x, y + h, x, y, r);
    ctx.arcTo(x, y, x + w, y, r);
    ctx.closePath();
  }

  function renderCollage() {
    const has = colImgs.length > 0;
    $("colEmpty").style.display = has ? "none" : "flex";
    $("colCanvasStage").classList.toggle("show", has);
    $("colStrip").style.display = has ? "flex" : "none";
    $("btnColCopy").disabled = !has;
    $("btnColSave").disabled = !has;
    if (!has) return;

    const base = 1600;
    const cw = colAspect >= 1 ? base : Math.round(base * colAspect);
    const ch = colAspect >= 1 ? Math.round(base / colAspect) : base;
    colCanvas.width = cw; colCanvas.height = ch;
    colCtx.clearRect(0, 0, cw, ch);
    if (colBg !== "transparent") {
      colCtx.fillStyle = colBg;
      colCtx.fillRect(0, 0, cw, ch);
    }

    const gap = parseInt($("colGap").value, 10) * 2;
    const rad = parseInt($("colRad").value, 10) * 2;
    const cells = LAYOUTS[colLayout] || LAYOUTS["2x2"];

    cells.forEach(([rx, ry, rw, rh], idx) => {
      const x = rx * cw + gap / 2;
      const y = ry * ch + gap / 2;
      const w = rw * cw - gap;
      const h = rh * ch - gap;
      if (w <= 2 || h <= 2) return;
      colCtx.save();
      roundedRectPath(colCtx, x, y, w, h, rad);
      colCtx.clip();
      const item = colImgs[idx];
      if (item && item.img) {
        const im = item.img;
        const scale = Math.max(w / im.naturalWidth, h / im.naturalHeight);
        const dw = im.naturalWidth * scale, dh = im.naturalHeight * scale;
        colCtx.drawImage(im, x + (w - dw) / 2, y + (h - dh) / 2, dw, dh);
      } else {
        colCtx.fillStyle = "rgba(255,255,255,0.05)";
        colCtx.fillRect(x, y, w, h);
      }
      colCtx.restore();
    });
  }

  function renderColStrip() {
    $("colStrip").innerHTML = colImgs.map((it, i) => `
      <div class="thumb-item ${colSwapIdx === i ? "active" : ""}" data-ci="${i}">
        <img src="${it.src}" />
        <button class="thumb-del" data-cdel="${i}">×</button>
      </div>
    `).join("");
  }

  function addCollagePaths(paths) {
    paths.filter(isImagePath).forEach((p) => {
      const src = convertFileSrc(p);
      const img = new Image();
      img.crossOrigin = "anonymous";
      img.onload = () => {
        colImgs.push({ path: p, src, img });
        // Auto-select matching layout on first batch
        if (colImgs.length === 3 && colLayout === "2x1") colLayout = "1+2";
        else if (colImgs.length === 4 && (colLayout === "2x1" || colLayout === "1+2")) colLayout = "2x2";
        else if (colImgs.length >= 5 && colLayout === "2x2") colLayout = "bento";
        document.querySelectorAll("#colLayouts .chip").forEach((x) => x.classList.toggle("active", x.dataset.cl === colLayout));
        renderColStrip();
        renderCollage();
      };
      img.src = src;
    });
  }

  const pickCol = async () => {
    const list = await invoke("pick_files", { title: "Select Photos for Collage", multi: true, filterKind: "image" });
    if (list.length) addCollagePaths(list);
  };
  $("btnColAdd").onclick = pickCol;
  $("colEmpty").onclick = pickCol;
  $("btnColClear").onclick = () => { colImgs = []; colSwapIdx = -1; renderColStrip(); renderCollage(); };
  $("colStrip").addEventListener("click", (e) => {
    const del = e.target.closest("[data-cdel]");
    if (del) { colImgs.splice(Number(del.dataset.cdel), 1); colSwapIdx = -1; renderColStrip(); renderCollage(); return; }
    const item = e.target.closest("[data-ci]");
    if (!item) return;
    const idx = Number(item.dataset.ci);
    if (colSwapIdx === -1) { colSwapIdx = idx; }
    else if (colSwapIdx === idx) { colSwapIdx = -1; }
    else { [colImgs[colSwapIdx], colImgs[idx]] = [colImgs[idx], colImgs[colSwapIdx]]; colSwapIdx = -1; renderCollage(); }
    renderColStrip();
  });
  $("colLayouts").addEventListener("click", (e) => {
    const b = e.target.closest("[data-cl]");
    if (!b) return;
    document.querySelectorAll("#colLayouts .chip").forEach((x) => x.classList.remove("active"));
    b.classList.add("active"); colLayout = b.dataset.cl; renderCollage();
  });
  $("colAspects").addEventListener("click", (e) => {
    const b = e.target.closest("[data-ca]");
    if (!b) return;
    document.querySelectorAll("#colAspects .chip").forEach((x) => x.classList.remove("active"));
    b.classList.add("active"); colAspect = parseFloat(b.dataset.ca) || 1; renderCollage();
  });
  $("colGap").oninput = () => { $("colGapVal").textContent = $("colGap").value + " px"; renderCollage(); };
  $("colRad").oninput = () => { $("colRadVal").textContent = $("colRad").value + " px"; renderCollage(); };
  $("colBgSwatches").addEventListener("click", (e) => {
    const b = e.target.closest("[data-bg]");
    if (!b) return;
    document.querySelectorAll("#colBgSwatches .swatch").forEach((x) => x.classList.remove("active"));
    b.classList.add("active"); colBg = b.dataset.bg; renderCollage();
  });
  $("btnColCopy").onclick = async () => {
    await invoke("copy_canvas_image", { dataB64: colCanvas.toDataURL("image/png") });
    toast("Collage copied to clipboard");
  };
  $("btnColSave").onclick = async () => {
    const ext = $("colFmt").value;
    const res = await invoke("save_canvas_image", {
      dataB64: exportCanvasDataUrl(colCanvas, ext),
      stem: "Collage",
      ext,
      copyClipboard: false,
    });
    showResult(res);
    toast("Collage saved!");
  };

  // ==================== 7. BATCH FILE CONVERTER ====================
  let convQueue = [];
  function renderConvList() {
    const has = convQueue.length > 0;
    $("convEmpty").style.display = has ? "none" : "flex";
    $("convList").classList.toggle("show", has);
    $("btnConvRun").disabled = !has;
    $("convList").innerHTML = convQueue.map((it, i) => `
      <div class="conv-row">
        <div style="min-width:0;flex:1">
          <div class="conv-name">${esc(it.name)}</div>
          <div class="conv-sub">${esc(it.detail)}</div>
        </div>
        <div class="row">
          <span class="conv-badge ${it.status}">${esc(it.badge)}</span>
          ${it.outPath ? `<button class="btn btn-sm" data-crev="${i}">Folder</button>` : ""}
          <button class="btn btn-sm" data-cdel="${i}">×</button>
        </div>
      </div>
    `).join("");
  }
  function addConvPaths(paths) {
    paths.forEach((p) => {
      if (!convQueue.some((x) => x.path === p)) {
        convQueue.push({ path: p, name: fileNameOf(p), detail: p, status: "", badge: "Ready", outPath: "" });
      }
    });
    renderConvList();
  }
  const pickConv = async () => {
    const list = await invoke("pick_files", { title: "Select Files to Convert", multi: true, filterKind: "all" });
    if (list.length) addConvPaths(list);
  };
  $("btnConvAdd").onclick = pickConv;
  $("convEmpty").onclick = pickConv;
  $("btnConvClear").onclick = () => { convQueue = []; renderConvList(); };
  $("convList").addEventListener("click", (e) => {
    const rev = e.target.closest("[data-crev]");
    if (rev) { const it = convQueue[Number(rev.dataset.crev)]; if (it?.outPath) invoke("reveal_file", { path: it.outPath }); return; }
    const del = e.target.closest("[data-cdel]");
    if (del) { convQueue.splice(Number(del.dataset.cdel), 1); renderConvList(); }
  });
  $("btnConvRun").onclick = async () => {
    if (!convQueue.length) return;
    $("btnConvRun").disabled = true;
    const fmt = $("convFmt").value;
    const quality = $("convQual").value;
    const maxH = parseInt($("convMaxH").value, 10) || 0;
    let doneCount = 0;
    for (let i = 0; i < convQueue.length; i++) {
      const it = convQueue[i];
      it.badge = "Converting..."; it.status = ""; renderConvList();
      setJob(true, Math.round((i / convQueue.length) * 100), `Converting ${it.name} (${i + 1}/${convQueue.length})...`);
      try {
        const res = await invoke("run_convert_file", {
          req: { input_path: it.path, target_format: fmt, quality, max_height: maxH },
        });
        it.status = "done";
        it.badge = fmtSize(res.size);
        it.detail = `${fmtSize(res.original_size)} → ${fmtSize(res.size)} (${res.filename})`;
        it.outPath = res.output_path;
        doneCount++;
      } catch (e) {
        it.status = "err";
        it.badge = "Error";
        it.detail = String(e);
      }
      renderConvList();
    }
    setJob(false);
    $("btnConvRun").disabled = false;
    toast(`Converted ${doneCount}/${convQueue.length} files`);
  };

  // ==================== GLOBAL DRAG & DROP + KEYBOARD + CLIPBOARD PASTE ====================
  listen("native-drag-hover", (ev) => $("dropVeil").classList.toggle("show", Boolean(ev.payload)));
  listen("native-drop-paths", (ev) => {
    const paths = Array.isArray(ev.payload) ? ev.payload : [];
    if (!paths.length) return;
    if (activeTool === "trim") loadTrimVideo(paths[0]);
    else if (activeTool === "gif") {
      if (paths.length > 1 || isImagePath(paths[0])) { setGifMode("images"); gifImgs.push(...paths.filter(isImagePath)); renderGifImgStrip(); }
      else loadGifVideo(paths[0]);
    } else if (activeTool === "discord") loadDiscordVideo(paths[0]);
    else if (activeTool === "audio") loadAudioFile(paths[0]);
    else if (activeTool === "photo") { if (isImagePath(paths[0])) loadPhotoPath(paths[0]); else toast("Drop an image file"); }
    else if (activeTool === "collage") addCollagePaths(paths);
    else if (activeTool === "convert") addConvPaths(paths);
  });

  window.addEventListener("paste", (e) => {
    const items = Array.from(e.clipboardData?.items || []);
    const imgItem = items.find((it) => it.type && it.type.startsWith("image/"));
    if (!imgItem) return;
    const blob = imgItem.getAsFile();
    if (!blob) return;
    e.preventDefault();
    const url = URL.createObjectURL(blob);
    const img = new Image();
    img.onload = () => {
      switchTool("photo");
      loadPhotoFromImage(img, "Clipboard.png");
      URL.revokeObjectURL(url);
      toast("Pasted image into Photo Editor");
    };
    img.src = url;
  });

  window.addEventListener("keydown", (e) => {
    const tag = (document.activeElement?.tagName || "").toLowerCase();
    if (tag === "input" || tag === "textarea" || tag === "select") return;
    if (activeTool === "trim" && trimPath) {
      if (e.code === "Space") { e.preventDefault(); $("btnTrimPlay").click(); }
      else if (e.key === "i" || e.key === "I") $("btnTrimSetIn").click();
      else if (e.key === "o" || e.key === "O") $("btnTrimSetOut").click();
      else if (e.key === "ArrowLeft") { trimVid.currentTime = Math.max(0, trimVid.currentTime - 0.1); }
      else if (e.key === "ArrowRight") { trimVid.currentTime = Math.min(trimVid.duration || 0, trimVid.currentTime + 0.1); }
    } else if (activeTool === "photo") {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z") { e.preventDefault(); $("btnPhUndo").click(); }
      else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "y") { e.preventDefault(); $("btnPhRedo").click(); }
    }
  });

  refreshConfig();
})();
