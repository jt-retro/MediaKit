(() => {
  const { invoke, convertFileSrc } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;

  let activeTool = "trim";
  let ffReady = false;
  let ytReady = false;
  let monitors = [];
  let convCancelled = false;
  let lastResultPath = "";
  const recentExports = [];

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
  const isGifPath = (p) => /\.gif$/i.test(p);
  const isPdfPath = (p) => /\.pdf$/i.test(p);
  const isImagePath = (p) => /\.(png|jpe?g|webp|bmp|gif|ico|jfif)$/i.test(p);
  const isStaticImagePath = (p) => /\.(png|jpe?g|webp|bmp|ico|jfif)$/i.test(p);

  function toast(msg) {
    const rack = $("toastRack");
    const el = document.createElement("div");
    el.className = "toast";
    el.textContent = msg;
    rack.appendChild(el);
    setTimeout(() => el.remove(), 2600);
  }

  function setJob(show, pct = 0, label = "Processing...", cancelable = true) {
    $("jobBar").classList.toggle("show", show);
    $("jobLabel").textContent = label;
    $("jobPct").textContent = `${Math.round(pct)}%`;
    $("jobFill").style.width = `${Math.max(0, Math.min(100, pct))}%`;
    const btn = $("btnCancelJob");
    if (btn) {
      btn.style.display = show && cancelable ? "inline-flex" : "none";
      if (show) btn.disabled = false;
    }
  }

  $("btnCancelJob").onclick = async () => {
    $("btnCancelJob").disabled = true;
    $("jobLabel").textContent = "Cancelling...";
    convCancelled = true;
    try { await invoke("cancel_active_job"); } catch {}
  };

  function handleJobErr(prefix, e) {
    if (String(e).includes("Cancelled")) toast("Job cancelled");
    else toast(`${prefix}: ${e}`);
  }

  function renderExportsModal() {
    const badge = $("exportsBadge");
    badge.textContent = recentExports.length;
    badge.style.display = recentExports.length ? "inline-block" : "none";
    const box = $("exportsList");
    if (!recentExports.length) {
      box.innerHTML = `<div style="text-align:center;color:var(--text-2);padding:24px 0;font-size:12.5px">No exports yet in this session.</div>`;
      return;
    }
    box.innerHTML = recentExports.map((it, i) => `
      <div class="conv-row">
        <div style="min-width:0;flex:1">
          <div class="conv-name">${esc(it.filename)}</div>
          <div class="conv-sub">${fmtSize(it.size)} · ${esc(it.time)}</div>
        </div>
        <div class="row">
          ${isImagePath(it.output_path) ? `<button class="btn btn-sm" data-exp-edit="${i}">Edit</button>` : ""}
          <button class="btn btn-sm" data-exp-rev="${i}">Folder</button>
        </div>
      </div>
    `).join("");
  }

  function showResult(res) {
    lastResultPath = res.output_path || "";
    const diff = res.original_size > 0
      ? ` (${fmtSize(res.original_size)} → ${fmtSize(res.size)})`
      : ` (${fmtSize(res.size)})`;
    $("resultMsg").textContent = `${res.message}: ${res.filename}${diff}`;
    $("resultBar").classList.add("show");
    if (res.output_path) {
      recentExports.unshift({
        filename: res.filename,
        output_path: res.output_path,
        size: res.size,
        time: new Date().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }),
      });
      if (recentExports.length > 30) recentExports.pop();
      renderExportsModal();
    }
  }

  $("btnOpenExports").onclick = () => { renderExportsModal(); $("exportsModal").classList.add("show"); };
  $("btnCloseExports").onclick = () => $("exportsModal").classList.remove("show");
  $("exportsModal").onclick = (e) => { if (e.target.id === "exportsModal") $("exportsModal").classList.remove("show"); };
  $("btnExpOpenDir").onclick = () => invoke("open_output_dir");
  $("exportsList").addEventListener("click", (e) => {
    const rev = e.target.closest("[data-exp-rev]");
    if (rev) { const it = recentExports[Number(rev.dataset.expRev)]; if (it) invoke("reveal_file", { path: it.output_path }); return; }
    const ed = e.target.closest("[data-exp-edit]");
    if (ed) {
      const it = recentExports[Number(ed.dataset.expEdit)];
      if (it) { $("exportsModal").classList.remove("show"); switchTool("photo"); loadPhotoPath(it.output_path); }
    }
  });

  $("btnResReveal").onclick = () => { if (lastResultPath) invoke("reveal_file", { path: lastResultPath }); };
  $("btnResClose").onclick = () => $("resultBar").classList.remove("show");

  // ==================== NAVIGATION & CONFIG ====================
  function switchTool(tool) {
    if (activeTool === "record" && tool !== "record" && !recActive && recOverlayOpen) {
      closeRecOverlay();
    }
    activeTool = tool;
    document.querySelectorAll("#navList .nav-btn").forEach((b) => b.classList.toggle("active", b.dataset.tool === tool));
    document.querySelectorAll(".tool-page").forEach((p) => p.classList.toggle("active", p.id === "page-" + tool));
  }
  $("navList").addEventListener("click", (e) => {
    const b = e.target.closest("[data-tool]");
    if (b) switchTool(b.dataset.tool);
  });

  function friendlyGpuName(enc) {
    if (enc === "h264_nvenc") return "NVIDIA NVENC";
    if (enc === "h264_amf") return "AMD AMF";
    if (enc === "h264_qsv") return "Intel QuickSync";
    return "CPU";
  }

  function updateFfUI(st) {
    ffReady = !!(st && st.ready);
    $("ffDot").classList.toggle("ok", ffReady);
    $("ffText").textContent = ffReady ? "Installed" : "Not installed";
    $("btnSettingsFf").textContent = ffReady ? "Reinstall" : "Install";
    $("ffBanner").classList.toggle("show", !ffReady);
    $("gpuEncText").textContent = ffReady ? friendlyGpuName(st.gpu_encoder) : "—";
  }

  function updateYtUI(st) {
    ytReady = !!(st && st.ready);
    $("ytDot").classList.toggle("ok", ytReady);
    $("ytText").textContent = ytReady ? "Installed" : "Not installed";
    $("btnSettingsYt").textContent = ytReady ? "Update" : "Install";
    $("dlSetupBanner").style.display = ytReady ? "none" : "flex";
  }

  function themeBrandHex() {
    return getComputedStyle(document.documentElement).getPropertyValue("--brand").trim() || "#e86c2c";
  }
  function themeBrandTint() {
    return getComputedStyle(document.documentElement).getPropertyValue("--brand-tint").trim() || "rgba(232, 108, 44, 0.18)";
  }
  function applyTheme(theme) {
    const t = theme || "carbon-amber";
    if (t === "carbon-amber") document.documentElement.removeAttribute("data-theme");
    else document.documentElement.setAttribute("data-theme", t);
    if ($("selTheme")) $("selTheme").value = t;
    if (typeof drawWaveform === "function" && audPath) drawWaveform();
    if (typeof renderCollage === "function" && colImgs && colImgs.length) renderCollage();
    if (typeof renderPhoto === "function" && phBaseCanvas) renderPhoto();
  }

  async function refreshConfig() {
    try {
      const cfg = await invoke("get_app_config");
      applyTheme(cfg.theme || "carbon-amber");
      updateFfUI(cfg.ffmpeg);
      updateYtUI(cfg.ytdlp);
      if (Array.isArray(cfg.monitors)) populateMonitors(cfg.monitors);
      $("chkUseGpu").checked = cfg.use_gpu !== false;
      $("outDirPath").textContent = cfg.output_dir;
      $("outDirPath").title = cfg.output_dir;
    } catch {}
  }

  $("selTheme").onchange = async () => {
    const val = $("selTheme").value;
    applyTheme(val);
    try { await invoke("set_theme", { theme: val }); } catch {}
  };

  $("chkUseGpu").onchange = async () => {
    const on = $("chkUseGpu").checked;
    await invoke("set_use_gpu", { enabled: on });
    toast(on ? "GPU encoding enabled" : "Switched to CPU encoding");
  };

  async function triggerDownloadFfmpeg() {
    $("btnDownloadFf").disabled = true;
    $("btnSettingsFf").disabled = true;
    setJob(true, 1, "Downloading video engine...", false);
    try {
      const st = await invoke("download_ffmpeg");
      updateFfUI(st);
      toast("Video engine installed");
    } catch (e) {
      toast("Download failed: " + e);
    } finally {
      setJob(false);
      $("btnDownloadFf").disabled = false;
      $("btnSettingsFf").disabled = false;
    }
  }
  async function triggerDownloadYtdlp() {
    $("btnDlInstall").disabled = true;
    $("btnSettingsYt").disabled = true;
    setJob(true, 1, "Downloading link engine...", false);
    try {
      const st = await invoke("download_ytdlp");
      updateYtUI(st);
      toast("Link downloader installed");
    } catch (e) {
      toast("Install failed: " + e);
    } finally {
      setJob(false);
      $("btnDlInstall").disabled = false;
      $("btnSettingsYt").disabled = false;
    }
  }
  $("btnDownloadFf").onclick = triggerDownloadFfmpeg;
  $("btnSettingsFf").onclick = triggerDownloadFfmpeg;
  $("btnDlInstall").onclick = triggerDownloadYtdlp;
  $("btnSettingsYt").onclick = triggerDownloadYtdlp;
  $("btnOpenSettings").onclick = () => $("settingsModal").classList.add("show");
  $("btnCloseSettings").onclick = () => $("settingsModal").classList.remove("show");
  $("settingsModal").onclick = (e) => { if (e.target.id === "settingsModal") $("settingsModal").classList.remove("show"); };
  $("btnOpenOut").onclick = () => invoke("open_output_dir");
  $("btnChangeOut").onclick = async () => {
    const p = await invoke("pick_output_dir");
    if (p) {
      $("outDirPath").textContent = p;
      $("outDirPath").title = p;
      toast("Output folder updated");
    }
  };
  $("btnResetOut").onclick = async () => {
    const p = await invoke("reset_output_dir");
    if (p) {
      $("outDirPath").textContent = p;
      $("outDirPath").title = p;
      toast("Output folder reset");
    }
  };

  listen("ffmpeg-download-progress", (ev) => {
    const d = ev.payload || {};
    setJob(true, d.pct || 0, d.label || "Downloading video engine...", false);
  });
  listen("ytdlp-download-progress", (ev) => {
    const d = ev.payload || {};
    setJob(true, d.pct || 0, d.label || "Downloading link engine...", false);
  });
  listen("job-progress", (ev) => {
    const d = ev.payload || {};
    setJob(true, d.pct || 0, d.label || "Processing...", true);
  });

  const filmstripTokens = new WeakMap();
  async function loadFilmstrip(imgEl, path) {
    if (!imgEl) return;
    const tok = (filmstripTokens.get(imgEl) || 0) + 1;
    filmstripTokens.set(imgEl, tok);
    imgEl.classList.remove("show");
    imgEl.removeAttribute("src");
    if (!ffReady || !path) return;
    try {
      const dataUrl = await invoke("generate_filmstrip", { path });
      if (filmstripTokens.get(imgEl) !== tok) return;
      if (dataUrl) {
        imgEl.src = dataUrl;
        imgEl.classList.add("show");
      }
    } catch {}
  }

  // ==================== 60 FPS SMOOTH DUAL-HANDLE TIMELINE ====================
  function bindTimeline(opts) {
    const { track, ruler, range, playhead, handleIn, handleOut, media, loopChk, onChange } = opts;
    const state = { duration: 0, start: 0, end: 0 };
    let rafId = null;

    function renderRuler() {
      if (!ruler) return;
      const d = state.duration || 0;
      if (d <= 0) { ruler.innerHTML = ""; return; }
      const steps = 6;
      let html = "";
      for (let i = 0; i <= steps; i++) {
        const pct = (i / steps) * 100;
        const align = i === 0 ? "translateX(0)" : i === steps ? "translateX(-100%)" : "translateX(-50%)";
        html += `<span class="tl-tick" style="left:${pct}%;transform:${align}">${fmtTime((i / steps) * d)}</span>`;
      }
      ruler.innerHTML = html;
    }

    function renderPlayheadOnly() {
      const d = state.duration || 1;
      const cur = (media.currentTime || 0) / d * 100;
      playhead.style.left = Math.min(100, Math.max(0, cur)) + "%";
      if (onChange) onChange(state, true);
    }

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
      if (onChange) onChange(state, false);
    }

    function startRaf() {
      if (rafId !== null) return;
      const tick = () => {
        if (media.paused || media.ended) {
          rafId = null;
          renderPlayheadOnly();
          return;
        }
        if (state.end > 0 && media.currentTime >= state.end) {
          const shouldLoop = !loopChk || loopChk.checked;
          if (shouldLoop) {
            media.currentTime = state.start;
          } else {
            media.pause();
            media.currentTime = state.end;
            rafId = null;
            renderPlayheadOnly();
            return;
          }
        }
        renderPlayheadOnly();
        rafId = requestAnimationFrame(tick);
      };
      rafId = requestAnimationFrame(tick);
    }

    media.addEventListener("play", startRaf);
    media.addEventListener("seeked", renderPlayheadOnly);
    media.addEventListener("pause", () => { if (rafId) { cancelAnimationFrame(rafId); rafId = null; } renderPlayheadOnly(); });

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
      media.currentTime = fracFromEvent(e) * state.duration;
      render();
    });

    window.addEventListener("pointermove", (e) => {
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
    });
    window.addEventListener("pointerup", () => { dragging = null; });

    return {
      state,
      setDuration(dur) {
        state.duration = dur || 0;
        state.start = 0;
        state.end = dur || 0;
        renderRuler();
        render();
      },
      setRange(s, e) {
        state.start = Math.max(0, Math.min(s, state.duration));
        state.end = Math.max(state.start + 0.05, Math.min(e, state.duration));
        render();
      },
      render,
    };
  }

  // ==================== REUSABLE VISUAL CROP BOX ====================
  function bindCropBox(overlay, box, onUpdate) {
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
    track: $("trimTrack"), ruler: $("trimRuler"), range: $("trimRange"), playhead: $("trimPlayhead"),
    handleIn: $("trimHandleIn"), handleOut: $("trimHandleOut"), media: trimVid, loopChk: $("chkTrimLoop"),
    onChange(s, playheadOnly) {
      $("trimTimeCur").textContent = fmtTime(trimVid.currentTime);
      if (!playheadOnly) {
        if (document.activeElement !== $("trimInNum")) $("trimInNum").value = s.start.toFixed(2);
        if (document.activeElement !== $("trimOutNum")) $("trimOutNum").value = s.end.toFixed(2);
        $("trimTimeSel").textContent = `${(s.end - s.start).toFixed(1)}s`;
      }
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
    $("btnTrimGrab").style.display = "inline-flex";
    $("btnTrimEditFrame").style.display = "inline-flex";
    $("btnTrimToGif").style.display = "inline-flex";
    $("btnTrimToDiscord").style.display = "inline-flex";
    trimVid.src = convertFileSrc(path);
    trimVid.load();
    loadFilmstrip($("trimFilmstrip"), path);
    try {
      trimInfo = await invoke("probe_media", { path });
      $("trimMeta").style.display = "inline-block";
      $("trimMeta").textContent = `${trimInfo.width}×${trimInfo.height} · ${fmtSize(trimInfo.size)} · ${trimInfo.fps || 30}fps`;
    } catch { trimInfo = null; }
  }
  trimVid.addEventListener("loadedmetadata", () => {
    trimTl.setDuration(trimVid.duration || (trimInfo?.duration || 0));
    if (!trimInfo) trimInfo = { width: trimVid.videoWidth, height: trimVid.videoHeight, duration: trimVid.duration, size: 0, fps: 30 };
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
  $("btnTrimPlay").onclick = () => {
    if (trimVid.paused) {
      if (trimVid.currentTime < trimTl.state.start || trimVid.currentTime >= trimTl.state.end) trimVid.currentTime = trimTl.state.start;
      trimVid.play();
    } else trimVid.pause();
  };
  trimVid.addEventListener("pause", () => $("btnTrimPlay").textContent = "Play");
  trimVid.addEventListener("play", () => $("btnTrimPlay").textContent = "Pause");
  $("btnTrimPrevF").onclick = () => { trimVid.pause(); const step = 1 / (trimInfo?.fps || 30); trimVid.currentTime = Math.max(0, trimVid.currentTime - step); };
  $("btnTrimNextF").onclick = () => { trimVid.pause(); const step = 1 / (trimInfo?.fps || 30); trimVid.currentTime = Math.min(trimVid.duration || 0, trimVid.currentTime + step); };
  $("btnTrimSetIn").onclick = () => trimTl.setRange(trimVid.currentTime, trimTl.state.end);
  $("btnTrimSetOut").onclick = () => trimTl.setRange(trimTl.state.start, trimVid.currentTime);
  $("btnTrimResetRange").onclick = () => trimTl.setRange(0, trimTl.state.duration);
  $("trimInNum").onchange = () => trimTl.setRange(parseFloat($("trimInNum").value) || 0, trimTl.state.end);
  $("trimOutNum").onchange = () => trimTl.setRange(trimTl.state.start, parseFloat($("trimOutNum").value) || trimTl.state.duration);

  $("chkTrimCrop").onchange = () => {
    $("trimCropOverlay").classList.toggle("show", $("chkTrimCrop").checked);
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
  function captureCurrentVideoFrameCanvas() {
    const w = trimVid.videoWidth || 0, h = trimVid.videoHeight || 0;
    if (!w || !h) { toast("Video frame not loaded yet"); return null; }
    const c = document.createElement("canvas");
    c.width = w; c.height = h;
    c.getContext("2d").drawImage(trimVid, 0, 0, w, h);
    return c;
  }
  $("btnTrimGrab").onclick = async () => {
    try {
      const c = captureCurrentVideoFrameCanvas();
      if (!c) return;
      const res = await invoke("save_canvas_image", {
        dataB64: c.toDataURL("image/png"),
        stem: fileStemOf(trimPath) + "_frame",
        ext: "png",
        copyClipboard: true,
      });
      showResult(res);
      toast("Frame saved & copied to clipboard");
    } catch (e) {
      toast("Frame grab error: " + e);
    }
  };
  $("btnTrimEditFrame").onclick = () => {
    try {
      const c = captureCurrentVideoFrameCanvas();
      if (!c) return;
      const dataUrl = c.toDataURL("image/png");
      const img = new Image();
      img.onload = () => {
        switchTool("photo");
        loadPhotoFromImage(img, fileStemOf(trimPath) + "_frame.png");
        toast("Frame opened in Photo Editor");
      };
      img.src = dataUrl;
    } catch (e) {
      toast("Edit frame error: " + e);
    }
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
    } catch (e) { handleJobErr("Export error", e); }
    finally { setJob(false); $("btnTrimExport").disabled = false; }
  };

  // ==================== 2. GIF MAKER ====================
  let gifMode = "video", gifVidPath = "", gifVidInfo = null, gifWidth = 480, gifImgs = [], gifLoadTok = 0;
  const gifVid = $("gifVideo");
  const gifTl = bindTimeline({
    track: $("gifTrack"), ruler: $("gifRuler"), range: $("gifRange"), playhead: $("gifPlayhead"),
    handleIn: $("gifHandleIn"), handleOut: $("gifHandleOut"), media: gifVid, loopChk: $("chkGifLoop"),
    onChange(s, playheadOnly) {
      $("gifTimeCur").textContent = fmtTime(gifVid.currentTime);
      if (!playheadOnly) {
        if (document.activeElement !== $("gifInNum")) $("gifInNum").value = s.start.toFixed(2);
        if (document.activeElement !== $("gifOutNum")) $("gifOutNum").value = s.end.toFixed(2);
        $("gifTimeSel").textContent = `${(s.end - s.start).toFixed(1)}s`;
      }
    },
  });
  const gifCrop = bindCropBox($("gifCropOverlay"), $("gifCropBox"));

  function setGifMode(m) {
    gifMode = m;
    document.querySelectorAll("#gifModeSeg .seg-btn").forEach((b) => b.classList.toggle("active", b.dataset.gm === m));
    $("gifVidOpts").style.display = m === "video" ? "flex" : "none";
    $("gifImgOpts").style.display = m === "images" ? "flex" : "none";
    $("gifImgStrip").style.display = m === "images" && gifImgs.length ? "flex" : "none";
    $("gifTimeline").classList.toggle("show", m === "video" && !!gifVidPath);
    $("gifStageWrap").classList.toggle("show", m === "video" && !!gifVidPath);
    $("gifResultStage").classList.remove("show");
    $("btnGifBackVid").style.display = "none";
    $("gifEmpty").style.display = (m === "video" ? !gifVidPath : !gifImgs.length) ? "flex" : "none";
    $("gifEmptyTitle").textContent = m === "video" ? "Drop a video or GIF to create & optimize" : "Drop 2+ images to create an animated GIF";
    $("btnGifExport").disabled = m === "video" ? !gifVidPath : gifImgs.length < 2;
  }
  $("gifModeSeg").addEventListener("click", (e) => { const b = e.target.closest("[data-gm]"); if (b) setGifMode(b.dataset.gm); });

  let gifPendingRange = null;
  async function loadGifVideo(path, s = null, e = null) {
    const tok = ++gifLoadTok;
    gifVidPath = path;
    const isGif = isGifPath(path);
    gifPendingRange = (s !== null && e !== null) ? [s, e] : null;
    setGifMode("video");
    $("btnGifExport").textContent = isGif ? "Optimize / Export GIF" : "Create GIF";
    loadFilmstrip($("gifFilmstrip"), path);

    let playPath = path;
    if (isGif) {
      gifVid.pause();
      setJob(true, 35, "Preparing scrubbable GIF preview...", false);
      try {
        playPath = await invoke("prepare_gif_preview", { path });
      } catch (err) {
        toast("Preview error: " + err);
      } finally {
        setJob(false);
      }
      if (tok !== gifLoadTok) return;
    }

    gifVid.src = convertFileSrc(playPath) + (isGif ? "?t=" + Date.now() : "");
    gifVid.load();
    try {
      gifVidInfo = await invoke("probe_media", { path });
    } catch { gifVidInfo = null; }
  }
  gifVid.addEventListener("loadedmetadata", () => {
    gifTl.setDuration(gifVid.duration || (gifVidInfo?.duration || 0));
    if (!gifVidInfo || !gifVidInfo.width) gifVidInfo = { width: gifVid.videoWidth, height: gifVid.videoHeight, duration: gifVid.duration, fps: 15 };
    if (gifPendingRange) { gifTl.setRange(gifPendingRange[0], gifPendingRange[1]); gifPendingRange = null; }
    gifVid.currentTime = gifTl.state.start;
    gifCrop.render();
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
  $("btnGifPlay").onclick = () => {
    if (gifVid.paused) {
      if (gifVid.currentTime < gifTl.state.start || gifVid.currentTime >= gifTl.state.end) gifVid.currentTime = gifTl.state.start;
      gifVid.play();
    } else gifVid.pause();
  };
  gifVid.addEventListener("pause", () => $("btnGifPlay").textContent = "Play");
  gifVid.addEventListener("play", () => $("btnGifPlay").textContent = "Pause");
  $("btnGifPrevF").onclick = () => { gifVid.pause(); const step = 1 / (gifVidInfo?.fps || 15); gifVid.currentTime = Math.max(0, gifVid.currentTime - step); };
  $("btnGifNextF").onclick = () => { gifVid.pause(); const step = 1 / (gifVidInfo?.fps || 15); gifVid.currentTime = Math.min(gifVid.duration || 0, gifVid.currentTime + step); };
  $("btnGifSetIn").onclick = () => gifTl.setRange(gifVid.currentTime, gifTl.state.end);
  $("btnGifSetOut").onclick = () => gifTl.setRange(gifTl.state.start, gifVid.currentTime);
  $("gifInNum").onchange = () => gifTl.setRange(parseFloat($("gifInNum").value) || 0, gifTl.state.end);
  $("gifOutNum").onchange = () => gifTl.setRange(gifTl.state.start, parseFloat($("gifOutNum").value) || gifTl.state.duration);
  $("btnGifBackVid").onclick = () => {
    $("gifResultStage").classList.remove("show");
    $("gifStageWrap").classList.add("show");
    $("btnGifBackVid").style.display = "none";
  };
  $("chkGifCrop").onchange = () => {
    $("gifCropOverlay").classList.toggle("show", $("chkGifCrop").checked);
    gifCrop.render();
  };
  $("gifAspectGrid").addEventListener("click", (e) => {
    const b = e.target.closest("[data-ar]");
    if (!b) return;
    document.querySelectorAll("#gifAspectGrid .chip").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    $("chkGifCrop").checked = true;
    $("gifCropOverlay").classList.add("show");
    gifCrop.applyAspect(parseFloat(b.dataset.ar) || 0);
  });
  $("gifFps").oninput = () => $("gifFpsVal").textContent = $("gifFps").value + " fps";
  $("gifSpeed").oninput = () => {
    const v = parseFloat($("gifSpeed").value) || 1;
    $("gifSpeedVal").textContent = v.toFixed(2).replace(/\.00$/, ".0") + "x";
    gifVid.playbackRate = v;
  };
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
        const useCrop = $("chkGifCrop").checked && gifVidInfo && gifVidInfo.width > 0;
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
            white_bar_text: $("gifWhiteBarText").value,
            crop_x: useCrop ? Math.round(gifCrop.rect.x * gifVidInfo.width) : null,
            crop_y: useCrop ? Math.round(gifCrop.rect.y * gifVidInfo.height) : null,
            crop_w: useCrop ? Math.round(gifCrop.rect.w * gifVidInfo.width) : null,
            crop_h: useCrop ? Math.round(gifCrop.rect.h * gifVidInfo.height) : null,
            max_mb: parseFloat($("gifMaxMb").value) || 0,
            max_colors: parseInt($("gifColors").value, 10) || 256,
            dither: $("gifDither").value,
            stats_mode: $("gifStatsMode").value,
            loop_count: parseInt($("gifLoopCount").value, 10) || 0,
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
      if (gifMode === "video") $("btnGifBackVid").style.display = "inline-flex";
      toast("GIF ready!");
    } catch (e) { handleJobErr("GIF error", e); }
    finally { setJob(false); $("btnGifExport").disabled = false; }
  };

  // ==================== 3. DISCORD FIT (TARGET SIZE) ====================
  let dcPath = "", dcInfo = null, dcPendingRange = null;
  const dcVid = $("dcVideo");
  const dcTl = bindTimeline({
    track: $("dcTrack"), range: $("dcRange"), playhead: $("dcPlayhead"),
    handleIn: $("dcHandleIn"), handleOut: $("dcHandleOut"), media: dcVid,
    onChange(s, playheadOnly) {
      if (!playheadOnly) {
        $("dcTimeSel").textContent = `${fmtTime(s.start)} – ${fmtTime(s.end)} (${(s.end - s.start).toFixed(1)}s)`;
        updateDcEstimate();
      }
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
      <div>Output resolution: <b>${resLbl}</b></div>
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
    const list = await invoke("pick_files", { title: "Open Video to Compress", multi: false, filterKind: "video" });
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
    setJob(true, 2, "Compressing video...");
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
      toast("Compression complete!");
    } catch (e) { handleJobErr("Compression error", e); }
    finally { setJob(false); $("btnDcExport").disabled = false; }
  };

  // ==================== 4. AUDIO STUDIO (WITH LIVE WEB AUDIO API EQ/GAIN) ====================
  let audPath = "", audPeaks = [];
  let audCtx = null, audSrcNode = null, audBassNode = null, audTrebleNode = null, audGainNode = null;
  const audEl = $("audPlayer");

  function ensureAudioGraph() {
    if (audCtx) {
      if (audCtx.state === "suspended") audCtx.resume().catch(() => {});
      syncAudioLiveFx();
      return;
    }
    try {
      audCtx = new (window.AudioContext || window.webkitAudioContext)();
      audSrcNode = audCtx.createMediaElementSource(audEl);
      audBassNode = audCtx.createBiquadFilter();
      audBassNode.type = "lowshelf";
      audBassNode.frequency.value = 200;
      audTrebleNode = audCtx.createBiquadFilter();
      audTrebleNode.type = "highshelf";
      audTrebleNode.frequency.value = 3500;
      audGainNode = audCtx.createGain();
      audSrcNode.connect(audBassNode);
      audBassNode.connect(audTrebleNode);
      audTrebleNode.connect(audGainNode);
      audGainNode.connect(audCtx.destination);
      syncAudioLiveFx();
    } catch {}
  }

  function syncAudioLiveFx() {
    if (!audCtx || !audGainNode) return;
    const now = audCtx.currentTime;
    const volDb = parseFloat($("audVol").value) || 0;
    const bassDb = parseFloat($("audBass").value) || 0;
    const trebleDb = parseFloat($("audTreble").value) || 0;
    audGainNode.gain.setTargetAtTime(Math.pow(10, volDb / 20), now, 0.02);
    audBassNode.gain.setTargetAtTime(bassDb, now, 0.02);
    audTrebleNode.gain.setTargetAtTime(trebleDb, now, 0.02);
  }
  const audTl = bindTimeline({
    track: $("audTrack"), ruler: $("audRuler"), range: $("audRange"), playhead: $("audPlayhead"),
    handleIn: $("audHandleIn"), handleOut: $("audHandleOut"), media: audEl, loopChk: $("chkAudLoop"),
    onChange(s, playheadOnly) {
      if (!playheadOnly) {
        if (document.activeElement !== $("audInNum")) $("audInNum").value = s.start.toFixed(2);
        if (document.activeElement !== $("audOutNum")) $("audOutNum").value = s.end.toFixed(2);
        $("audTimeLbl").textContent = `${fmtTime(s.start)} – ${fmtTime(s.end)} (${(s.end - s.start).toFixed(1)}s)`;
      }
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
    ctx.fillStyle = themeBrandTint();
    ctx.fillRect(x1, 0, Math.max(0, x2 - x1), h);

    // Center zero line
    ctx.fillStyle = "rgba(255,255,255,0.08)";
    ctx.fillRect(0, h / 2, w, 1);

    const bars = audPeaks.length || 180;
    const bw = w / bars;
    const activeCol = themeBrandHex();
    for (let i = 0; i < bars; i++) {
      const amp = audPeaks.length ? audPeaks[i] : (0.18 + 0.52 * Math.abs(Math.sin(i * 0.27) * Math.cos(i * 0.11)));
      const bh = Math.max(4, amp * (h * 0.86));
      const x = i * bw;
      const inside = x >= x1 && x <= x2;
      ctx.fillStyle = inside ? activeCol : "#4e5058";
      ctx.fillRect(x + 0.8, (h - bh) / 2, Math.max(1.4, bw - 1.6), bh);
    }
    const px = ((audEl.currentTime || 0) / dur) * w;
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(px, 0, 2, h);
  }

  $("audWaveBox").addEventListener("pointerdown", (e) => {
    if (!audTl.state.duration) return;
    const r = $("audWaveBox").getBoundingClientRect();
    const frac = Math.max(0, Math.min(1, (e.clientX - r.left) / Math.max(1, r.width)));
    audEl.currentTime = frac * audTl.state.duration;
    drawWaveform();
  });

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
    try {
      const resp = await fetch(src);
      const ab = await resp.arrayBuffer();
      const ac = new (window.AudioContext || window.webkitAudioContext)();
      const decoded = await ac.decodeAudioData(ab);
      const ch = decoded.getChannelData(0);
      const bars = 220;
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
  $("btnAudPlay").onclick = () => {
    if (audEl.paused) {
      ensureAudioGraph();
      if (audEl.currentTime < audTl.state.start || audEl.currentTime >= audTl.state.end) audEl.currentTime = audTl.state.start;
      audEl.play();
    } else audEl.pause();
  };
  audEl.addEventListener("pause", () => $("btnAudPlay").textContent = "Play");
  audEl.addEventListener("play", () => { ensureAudioGraph(); $("btnAudPlay").textContent = "Pause"; });
  $("btnAudSetIn").onclick = () => audTl.setRange(audEl.currentTime, audTl.state.end);
  $("btnAudSetOut").onclick = () => audTl.setRange(audTl.state.start, audEl.currentTime);
  $("btnAudFull").onclick = () => audTl.setRange(0, audTl.state.duration);
  $("audInNum").onchange = () => audTl.setRange(parseFloat($("audInNum").value) || 0, audTl.state.end);
  $("audOutNum").onchange = () => audTl.setRange(audTl.state.start, parseFloat($("audOutNum").value) || audTl.state.duration);

  $("audVol").oninput = () => { $("audVolVal").textContent = ($("audVol").value > 0 ? "+" : "") + $("audVol").value + " dB"; syncAudioLiveFx(); };
  $("audBass").oninput = () => { $("audBassVal").textContent = ($("audBass").value > 0 ? "+" : "") + $("audBass").value + " dB"; syncAudioLiveFx(); };
  $("audTreble").oninput = () => { $("audTrebleVal").textContent = ($("audTreble").value > 0 ? "+" : "") + $("audTreble").value + " dB"; syncAudioLiveFx(); };
  $("audPitch").oninput = () => $("audPitchVal").textContent = ($("audPitch").value > 0 ? "+" : "") + $("audPitch").value + " st";
  $("audFadeIn").oninput = () => $("audFadeInVal").textContent = parseFloat($("audFadeIn").value).toFixed(1) + "s";
  $("audFadeOut").oninput = () => $("audFadeOutVal").textContent = parseFloat($("audFadeOut").value).toFixed(1) + "s";
  $("audSpeed").oninput = () => {
    const v = parseFloat($("audSpeed").value);
    $("audSpeedVal").textContent = v.toFixed(1) + "x";
    audEl.playbackRate = v;
  };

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
          normalize: $("chkAudNorm").checked,
          denoise: $("chkAudDenoise").checked,
          trim_silence: $("chkAudTrimSil").checked,
          reverse: $("chkAudReverse").checked,
          bass_db: parseFloat($("audBass").value) || 0,
          treble_db: parseFloat($("audTreble").value) || 0,
          pitch_semitones: parseFloat($("audPitch").value) || 0,
          channels: parseInt($("audChannels").value, 10) || 0,
          sample_rate: parseInt($("audSampleRate").value, 10) || 0,
        },
      });
      showResult(res);
      toast("Audio exported!");
    } catch (e) { handleJobErr("Audio error", e); }
    finally { setJob(false); $("btnAudExport").disabled = false; }
  };

  // ==================== 4B. MERGE & MUX ====================
  let mergeMode = "join", mergeClips = [], muxVidPath = "", muxAudPath = "";

  function setMergeMode(m) {
    mergeMode = m;
    document.querySelectorAll("#mergeModeSeg .seg-btn").forEach((b) => b.classList.toggle("active", b.dataset.mm === m));
    $("mergeJoinStage").style.display = m === "join" ? "flex" : "none";
    $("mergeMuxStage").style.display = m === "mux" ? "flex" : "none";
    $("mergeJoinOpts").style.display = m === "join" ? "flex" : "none";
    $("mergeMuxOpts").style.display = m === "mux" ? "flex" : "none";
    $("btnMergeAdd").style.display = m === "join" ? "inline-flex" : "none";
    $("btnMergeClear").style.display = m === "join" ? "inline-flex" : "none";
    $("btnMergeRun").textContent = m === "join" ? "Merge Clips" : "Combine Video & Audio";
    updateMergeReady();
  }

  function updateMergeReady() {
    $("btnMergeRun").disabled = mergeMode === "join" ? mergeClips.length < 2 : !(muxVidPath && muxAudPath);
  }

  function renderMergeList() {
    const has = mergeClips.length > 0;
    $("mergeEmpty").style.display = has ? "none" : "flex";
    $("mergeList").classList.toggle("show", has);
    $("mergeList").innerHTML = mergeClips.map((p, i) => `
      <div class="conv-row">
        <div style="min-width:0;flex:1">
          <div class="conv-name">${i + 1}. ${esc(fileNameOf(p))}</div>
          <div class="conv-sub">${esc(p)}</div>
        </div>
        <div class="row">
          ${i > 0 ? `<button class="btn btn-sm" data-mup="${i}">↑</button>` : ""}
          ${i < mergeClips.length - 1 ? `<button class="btn btn-sm" data-mdn="${i}">↓</button>` : ""}
          <button class="btn btn-sm" data-mdel="${i}">×</button>
        </div>
      </div>
    `).join("");
    updateMergeReady();
  }

  $("mergeModeSeg").addEventListener("click", (e) => { const b = e.target.closest("[data-mm]"); if (b) setMergeMode(b.dataset.mm); });
  const pickMergeVideos = async () => {
    const list = await invoke("pick_files", { title: "Select Videos to Join", multi: true, filterKind: "video" });
    if (list.length) { mergeClips.push(...list); renderMergeList(); }
  };
  $("btnMergeAdd").onclick = pickMergeVideos;
  $("mergeEmpty").onclick = pickMergeVideos;
  $("btnMergeClear").onclick = () => { mergeClips = []; renderMergeList(); };
  $("mergeList").addEventListener("click", (e) => {
    const up = e.target.closest("[data-mup]");
    if (up) { const i = Number(up.dataset.mup); [mergeClips[i - 1], mergeClips[i]] = [mergeClips[i], mergeClips[i - 1]]; renderMergeList(); return; }
    const dn = e.target.closest("[data-mdn]");
    if (dn) { const i = Number(dn.dataset.mdn); [mergeClips[i + 1], mergeClips[i]] = [mergeClips[i], mergeClips[i + 1]]; renderMergeList(); return; }
    const del = e.target.closest("[data-mdel]");
    if (del) { mergeClips.splice(Number(del.dataset.mdel), 1); renderMergeList(); }
  });
  $("btnMuxPickVid").onclick = async () => {
    const list = await invoke("pick_files", { title: "Select Video", multi: false, filterKind: "video" });
    if (list[0]) { muxVidPath = list[0]; $("muxVidName").textContent = fileNameOf(list[0]); updateMergeReady(); }
  };
  $("btnMuxPickAud").onclick = async () => {
    const list = await invoke("pick_files", { title: "Select Audio Track", multi: false, filterKind: "audio" });
    if (list[0]) { muxAudPath = list[0]; $("muxAudName").textContent = fileNameOf(list[0]); updateMergeReady(); }
  };
  $("muxVol").oninput = () => $("muxVolVal").textContent = $("muxVol").value + "%";
  $("btnMergeRun").onclick = async () => {
    $("btnMergeRun").disabled = true;
    setJob(true, 5, mergeMode === "join" ? "Merging clips..." : "Combining video & audio...");
    try {
      const res = mergeMode === "join"
        ? await invoke("run_merge_videos", { req: { video_paths: mergeClips, output_ext: $("mergeExt").value } })
        : await invoke("run_mux_audio", {
            req: {
              video_path: muxVidPath,
              audio_path: muxAudPath,
              mix_original: $("chkMuxMix").checked,
              audio_volume: (parseInt($("muxVol").value, 10) || 100) / 100,
              shortest: $("chkMuxShort").checked,
            },
          });
      showResult(res);
      toast(res.message);
    } catch (e) { handleJobErr("Error", e); }
    finally { setJob(false); updateMergeReady(); }
  };

  // ==================== 5. PHOTO EDITOR ====================
  const phCanvas = $("phCanvas");
  const phCtx = phCanvas.getContext("2d", { willReadFrequently: true });
  let phBaseCanvas = null, phName = "Photo", phHistory = [], phRedo = [];
  let phActiveTab = "adjust", phCompareOrig = false, phZoom = 0; // 0 = Fit, >0 = explicit scale (0.2..6.0)
  let phSpaceHeld = false, phPan = null;
  let phFx = { gray: false, sepia: false, invert: false };
  let phDrawTool = "none", phDrawColor = "#ef4444", phDrawing = false, phStart = null, phSnap = null;
  let phFloatText = null, phTextDrag = null;
  let phFrameBg = "none", phFrameCustom = "#2b2d31";
  let phContentOffX = 0, phContentOffY = 0;

  const FRAME_BACKDROPS = {
    slate: ["#3b3e46", "#1f2126"],
    indigo: ["#5865f2", "#2c327a"],
    ocean: ["#2b5876", "#1b3347"],
    warm: ["#6b483d", "#2b2124"],
    forest: ["#245440", "#182b24"],
    paper: "#f2f3f5",
    midnight: "#111214",
  };

  function wrapCanvasLines(ctx, text, maxW) {
    const out = [];
    for (const para of text.split(/\r?\n/)) {
      const words = para.trim().split(/\s+/).filter(Boolean);
      if (!words.length) continue;
      let cur = words[0];
      for (let i = 1; i < words.length; i++) {
        const test = cur + " " + words[i];
        if (ctx.measureText(test).width <= maxW) cur = test;
        else { out.push(cur); cur = words[i]; }
      }
      out.push(cur);
    }
    return out.slice(0, 6);
  }

  function drawFloatingTextOn(ctx, ft, drawGuide) {
    const txt = ($("phCaptionTxt").value || "").trim() || "Caption";
    const sz = parseInt($("sDrawSize").value, 10) || 8;
    const alpha = (parseInt($("sDrawAlpha").value, 10) || 100) / 100;
    const fs = Math.max(22, sz * 4.5);
    ctx.save();
    ctx.globalAlpha = alpha;
    ctx.font = `800 ${fs}px Impact, "Segoe UI", sans-serif`;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.lineWidth = Math.max(3, fs / 10);
    ctx.strokeStyle = "#000";
    ctx.fillStyle = phDrawColor;
    ctx.strokeText(txt, ft.x, ft.y);
    ctx.fillText(txt, ft.x, ft.y);
    const m = ctx.measureText(txt);
    ft.boxW = Math.max(40, m.width + 24);
    ft.boxH = Math.max(32, fs * 1.25);
    if (drawGuide) {
      ctx.globalAlpha = 1;
      ctx.strokeStyle = themeBrandHex();
      ctx.lineWidth = 2;
      ctx.setLineDash([6, 4]);
      ctx.strokeRect(ft.x - ft.boxW / 2, ft.y - ft.boxH / 2, ft.boxW, ft.boxH);
    }
    ctx.restore();
  }

  function stampFloatingText() {
    if (!phBaseCanvas || !phFloatText) return;
    const bctx = phBaseCanvas.getContext("2d");
    drawFloatingTextOn(bctx, phFloatText, false);
    phFloatText = null;
    $("phTextActions").style.display = "none";
    pushPhHistory();
    renderPhoto();
    toast("Text stamped");
  }

  function cancelFloatingText() {
    if (!phFloatText) return;
    phFloatText = null;
    $("phTextActions").style.display = "none";
    renderPhoto();
  }

  const phCrop = bindCropBox($("phCropOverlay"), $("phCropBox"));

  // ---- Indexed Color Quantizer (Median-Cut + Forced + Floyd-Steinberg / Bayer 4x4) ----
  const BAYER_4X4 = [
    [0, 8, 2, 10],
    [12, 4, 14, 6],
    [3, 11, 1, 9],
    [15, 7, 13, 5],
  ];

  function buildMedianCutPalette(data, maxColors, keepTrans) {
    const samples = [];
    const totalPx = data.length / 4;
    const stride = Math.max(1, Math.floor(totalPx / 12000));
    for (let i = 0; i < totalPx; i += stride) {
      const idx = i * 4;
      if (keepTrans && data[idx + 3] < 128) continue;
      samples.push([data[idx], data[idx + 1], data[idx + 2]]);
    }
    if (!samples.length) return [[0, 0, 0], [255, 255, 255]];

    let boxes = [samples];
    while (boxes.length < maxColors) {
      let bestIdx = -1, bestRange = -1, bestCh = 0;
      for (let i = 0; i < boxes.length; i++) {
        const b = boxes[i];
        if (b.length < 2) continue;
        let rMin = 255, rMax = 0, gMin = 255, gMax = 0, bMin = 255, bMax = 0;
        for (let j = 0; j < b.length; j++) {
          const p = b[j];
          if (p[0] < rMin) rMin = p[0]; if (p[0] > rMax) rMax = p[0];
          if (p[1] < gMin) gMin = p[1]; if (p[1] > gMax) gMax = p[1];
          if (p[2] < bMin) bMin = p[2]; if (p[2] > bMax) bMax = p[2];
        }
        const rr = rMax - rMin, gr = gMax - gMin, br = bMax - bMin;
        const m = Math.max(rr, gr, br);
        if (m > bestRange) {
          bestRange = m; bestIdx = i;
          bestCh = m === rr ? 0 : m === gr ? 1 : 2;
        }
      }
      if (bestIdx === -1 || bestRange === 0) break;
      const box = boxes.splice(bestIdx, 1)[0];
      box.sort((a, b) => a[bestCh] - b[bestCh]);
      const mid = Math.floor(box.length / 2);
      boxes.push(box.slice(0, mid), box.slice(mid));
    }

    return boxes.map((b) => {
      let r = 0, g = 0, bl = 0;
      for (let j = 0; j < b.length; j++) { r += b[j][0]; g += b[j][1]; bl += b[j][2]; }
      const n = b.length || 1;
      return [Math.round(r / n), Math.round(g / n), Math.round(bl / n)];
    });
  }

  function buildIndexedPalette(data, mode, count, forced, keepTrans) {
    let pal = [];
    if (mode === "bw") {
      pal = [[0, 0, 0], [255, 255, 255]];
    } else if (mode === "gameboy") {
      pal = [[15, 56, 15], [48, 98, 48], [139, 172, 15], [155, 188, 15]];
    } else if (mode === "grayscale") {
      const n = Math.max(2, Math.min(256, count));
      for (let i = 0; i < n; i++) {
        const v = Math.round((i / (n - 1)) * 255);
        pal.push([v, v, v]);
      }
    } else if (mode === "websafe") {
      for (let r = 0; r <= 255; r += 51)
        for (let g = 0; g <= 255; g += 51)
          for (let b = 0; b <= 255; b += 51)
            pal.push([r, g, b]);
    } else {
      pal = buildMedianCutPalette(data, Math.max(2, Math.min(256, count)), keepTrans);
    }

    const forcedCols = forced === "bw"
      ? [[0, 0, 0], [255, 255, 255]]
      : forced === "primaries"
        ? [[0, 0, 0], [255, 255, 255], [255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0], [0, 255, 255], [255, 0, 255]]
        : [];
    for (const fc of forcedCols) {
      if (!pal.some((c) => c[0] === fc[0] && c[1] === fc[1] && c[2] === fc[2])) {
        if (pal.length >= count && mode !== "websafe") pal.pop();
        pal.push(fc);
      }
    }
    return pal;
  }

  function nearestColor(r, g, b, pal) {
    let best = pal[0], bestD = 1e12;
    for (let i = 0; i < pal.length; i++) {
      const p = pal[i];
      const dr = r - p[0], dg = g - p[1], db = b - p[2];
      const d = dr * dr * 0.30 + dg * dg * 0.59 + db * db * 0.11;
      if (d < bestD) { bestD = d; best = p; if (d === 0) break; }
    }
    return best;
  }

  function applyIndexedColorToCtx(ctx, w, h) {
    const mode = $("idxPalette").value;
    const count = Math.max(2, Math.min(256, parseInt($("idxColorsNum").value, 10) || 16));
    const forced = $("idxForced").value;
    const dither = $("idxDither").value;
    const amt = (parseInt($("idxAmount").value, 10) || 0) / 100;
    const keepTrans = $("chkIdxTrans").checked;

    const imgData = ctx.getImageData(0, 0, w, h);
    const d = imgData.data;
    const pal = buildIndexedPalette(d, mode, count, forced, keepTrans);

    if (dither === "diffusion" && amt > 0) {
      const buf = new Float32Array(d.length);
      for (let i = 0; i < d.length; i++) buf[i] = d[i];
      for (let y = 0; y < h; y++) {
        for (let x = 0; x < w; x++) {
          const i = (y * w + x) * 4;
          if (keepTrans && d[i + 3] < 128) { d[i + 3] = 0; continue; }
          const r = Math.max(0, Math.min(255, buf[i]));
          const g = Math.max(0, Math.min(255, buf[i + 1]));
          const b = Math.max(0, Math.min(255, buf[i + 2]));
          const [nr, ng, nb] = nearestColor(r, g, b, pal);
          d[i] = nr; d[i + 1] = ng; d[i + 2] = nb; d[i + 3] = 255;
          const er = (r - nr) * amt, eg = (g - ng) * amt, eb = (b - nb) * amt;
          const spread = (dx, dy, f) => {
            const nx = x + dx, ny = y + dy;
            if (nx >= 0 && nx < w && ny >= 0 && ny < h) {
              const ni = (ny * w + nx) * 4;
              buf[ni] += er * f; buf[ni + 1] += eg * f; buf[ni + 2] += eb * f;
            }
          };
          spread(1, 0, 7 / 16); spread(-1, 1, 3 / 16); spread(0, 1, 5 / 16); spread(1, 1, 1 / 16);
        }
      }
    } else {
      for (let y = 0; y < h; y++) {
        for (let x = 0; x < w; x++) {
          const i = (y * w + x) * 4;
          if (keepTrans && d[i + 3] < 128) { d[i + 3] = 0; continue; }
          let r = d[i], g = d[i + 1], b = d[i + 2];
          if (dither === "pattern" && amt > 0) {
            const delta = ((BAYER_4X4[y & 3][x & 3] / 16) - 0.5) * 64 * amt;
            r = Math.max(0, Math.min(255, r + delta));
            g = Math.max(0, Math.min(255, g + delta));
            b = Math.max(0, Math.min(255, b + delta));
          }
          const [nr, ng, nb] = nearestColor(r, g, b, pal);
          d[i] = nr; d[i + 1] = ng; d[i + 2] = nb; d[i + 3] = 255;
        }
      }
    }
    ctx.putImageData(imgData, 0, 0);
  }

  function applySharpenToCtx(ctx, w, h, strength) {
    if (strength <= 0) return;
    const src = ctx.getImageData(0, 0, w, h);
    const dst = ctx.createImageData(w, h);
    const s = src.data, d = dst.data;
    const a = (strength / 100) * 1.4;
    for (let y = 1; y < h - 1; y++) {
      for (let x = 1; x < w - 1; x++) {
        const i = (y * w + x) * 4;
        for (let c = 0; c < 3; c++) {
          const center = s[i + c] * (1 + 4 * a);
          const nbrs = (s[i - 4 + c] + s[i + 4 + c] + s[i - w * 4 + c] + s[i + w * 4 + c]) * a;
          d[i + c] = Math.max(0, Math.min(255, center - nbrs));
        }
        d[i + 3] = s[i + 3];
      }
    }
    ctx.putImageData(dst, 0, 0);
  }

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

  function renderPhoto(forExport = false) {
    if (!phBaseCanvas) return;
    const w = phBaseCanvas.width, h = phBaseCanvas.height;

    if (phCompareOrig && phHistory.length) {
      phContentOffX = 0; phContentOffY = 0;
      phCanvas.width = w; phCanvas.height = h;
      phCtx.clearRect(0, 0, w, h);
      phCtx.drawImage(phHistory[0], 0, 0, w, h);
      return;
    }

    const work = document.createElement("canvas");
    work.width = w; work.height = h;
    const wctx = work.getContext("2d", { willReadFrequently: true });

    const br = $("sBright").value, ct = $("sCont").value, st = $("sSat").value;
    const hue = parseInt($("sHue").value, 10) || 0;
    const warm = parseInt($("sWarm").value, 10) || 0;
    const sharp = parseInt($("sSharp").value, 10) || 0;
    const bl = $("sBlur").value;
    const vig = parseInt($("sVig").value, 10) || 0;

    const f = [
      `brightness(${br}%)`,
      `contrast(${ct}%)`,
      `saturate(${st}%)`,
      hue !== 0 ? `hue-rotate(${hue}deg)` : "",
      bl > 0 ? `blur(${bl}px)` : "",
      phFx.gray ? "grayscale(100%)" : "",
      phFx.sepia ? "sepia(100%)" : "",
      phFx.invert ? "invert(100%)" : "",
    ].filter(Boolean).join(" ");

    wctx.save();
    wctx.clearRect(0, 0, w, h);
    wctx.filter = f;
    wctx.drawImage(phBaseCanvas, 0, 0);
    wctx.filter = "none";

    if (warm !== 0) {
      wctx.fillStyle = warm > 0 ? `rgba(255,140,40,${(warm / 250).toFixed(3)})` : `rgba(40,140,255,${(-warm / 250).toFixed(3)})`;
      wctx.fillRect(0, 0, w, h);
    }
    if (vig > 0) {
      const g = wctx.createRadialGradient(w / 2, h / 2, Math.min(w, h) * 0.25, w / 2, h / 2, Math.max(w, h) * 0.72);
      g.addColorStop(0, "rgba(0,0,0,0)");
      g.addColorStop(1, `rgba(0,0,0,${(vig / 115).toFixed(2)})`);
      wctx.fillStyle = g;
      wctx.fillRect(0, 0, w, h);
    }
    wctx.restore();

    if (sharp > 0) applySharpenToCtx(wctx, w, h, sharp);
    if (phActiveTab === "indexed" && $("chkIdxPreview").checked) {
      applyIndexedColorToCtx(wctx, w, h);
    }
    if (phFloatText) {
      drawFloatingTextOn(wctx, phFloatText, !forExport);
    }

    let finalCanvas = work;
    let offX = 0, offY = 0;

    if (phActiveTab !== "crop") {
      // Optional White Top Caption Bar
      const barTxt = ($("phWhiteBarTxt")?.value || "").trim();
      if (barTxt) {
        const fs = Math.round(Math.max(18, Math.min(64, finalCanvas.width * 0.056)));
        const tmpC = document.createElement("canvas");
        const tmpCtx = tmpC.getContext("2d");
        tmpCtx.font = `700 ${fs}px "Segoe UI", Arial, sans-serif`;
        const lines = wrapCanvasLines(tmpCtx, barTxt, finalCanvas.width * 0.9);
        if (lines.length) {
          const lineH = Math.round(fs * 1.28);
          const padY = Math.round(fs * 0.55);
          const barH = lines.length * lineH + padY * 2;
          const barCanvas = document.createElement("canvas");
          barCanvas.width = finalCanvas.width;
          barCanvas.height = finalCanvas.height + barH;
          const bctx = barCanvas.getContext("2d");
          bctx.fillStyle = "#ffffff";
          bctx.fillRect(0, 0, barCanvas.width, barH);
          bctx.fillStyle = "#111214";
          bctx.font = `700 ${fs}px "Segoe UI", Arial, sans-serif`;
          bctx.textAlign = "center";
          bctx.textBaseline = "middle";
          lines.forEach((ln, idx) => {
            const cy = padY + idx * lineH + lineH / 2;
            bctx.fillText(ln, barCanvas.width / 2, cy);
          });
          bctx.drawImage(finalCanvas, 0, barH);
          finalCanvas = barCanvas;
          offY += barH;
        }
      }

      // Optional Screenshot Beautifier Frame
      const pad = parseInt($("sFrmPad")?.value || "0", 10) || 0;
      const rad = parseInt($("sFrmRad")?.value || "0", 10) || 0;
      const shad = parseInt($("sFrmShad")?.value || "0", 10) || 0;
      if (phFrameBg !== "none" && (pad > 0 || rad > 0)) {
        const fw = finalCanvas.width + pad * 2;
        const fh = finalCanvas.height + pad * 2;
        const framed = document.createElement("canvas");
        framed.width = fw; framed.height = fh;
        const fctx = framed.getContext("2d");
        const spec = phFrameBg === "custom" ? phFrameCustom : FRAME_BACKDROPS[phFrameBg];
        if (Array.isArray(spec)) {
          const grad = fctx.createLinearGradient(0, 0, fw, fh);
          grad.addColorStop(0, spec[0]);
          grad.addColorStop(1, spec[1]);
          fctx.fillStyle = grad;
        } else {
          fctx.fillStyle = spec || "#2b2d31";
        }
        fctx.fillRect(0, 0, fw, fh);

        if (shad > 0) {
          fctx.save();
          fctx.shadowColor = `rgba(0,0,0,${(shad / 135).toFixed(2)})`;
          fctx.shadowBlur = Math.max(12, Math.round((pad || 24) * 0.9));
          fctx.shadowOffsetY = Math.round((pad || 24) * 0.25);
          fctx.fillStyle = "#000";
          roundedRectPath(fctx, pad, pad, finalCanvas.width, finalCanvas.height, rad);
          fctx.fill();
          fctx.restore();
        }
        fctx.save();
        roundedRectPath(fctx, pad, pad, finalCanvas.width, finalCanvas.height, rad);
        fctx.clip();
        fctx.drawImage(finalCanvas, pad, pad);
        fctx.restore();

        finalCanvas = framed;
        offX += pad;
        offY += pad;
      }
    }

    phContentOffX = offX;
    phContentOffY = offY;
    phCanvas.width = finalCanvas.width;
    phCanvas.height = finalCanvas.height;
    phCtx.clearRect(0, 0, phCanvas.width, phCanvas.height);
    phCtx.drawImage(finalCanvas, 0, 0);

    $("phMeta").style.display = "inline-block";
    $("phMeta").textContent = `${phCanvas.width} × ${phCanvas.height} px`;
    $("phResW").value = w;
    $("phResH").value = h;
    if (phZoom > 0) {
      phCanvas.style.width = Math.round(phCanvas.width * phZoom) + "px";
      phCanvas.style.height = Math.round(phCanvas.height * phZoom) + "px";
    }
  }

  function applyPhotoZoom() {
    const stage = $("phCanvasStage");
    if (!phBaseCanvas) return;
    if (phZoom <= 0) {
      stage.classList.remove("zoomed");
      phCanvas.style.width = "";
      phCanvas.style.height = "";
      $("btnPhZoomFit").textContent = "Fit";
    } else {
      stage.classList.add("zoomed");
      phCanvas.style.width = Math.round(phCanvas.width * phZoom) + "px";
      phCanvas.style.height = Math.round(phCanvas.height * phZoom) + "px";
      $("btnPhZoomFit").textContent = Math.round(phZoom * 100) + "%";
    }
    if (phActiveTab === "crop") phCrop.render();
  }

  function stepPhotoZoom(delta, clientX = null, clientY = null) {
    if (!phBaseCanvas) return;
    const box = $("phStageBody");
    const boxRect = box.getBoundingClientRect();
    const oldRect = phCanvas.getBoundingClientRect();

    // Anchor point: mouse cursor if zooming with wheel, otherwise center of viewport
    const cx = clientX !== null ? clientX : (boxRect.left + boxRect.width / 2);
    const cy = clientY !== null ? clientY : (boxRect.top + boxRect.height / 2);
    const fx = oldRect.width > 0 ? (cx - oldRect.left) / oldRect.width : 0.5;
    const fy = oldRect.height > 0 ? (cy - oldRect.top) / oldRect.height : 0.5;
    const viewX = cx - boxRect.left;
    const viewY = cy - boxRect.top;

    if (phZoom <= 0) {
      phZoom = oldRect.width > 0 ? (oldRect.width / Math.max(1, phCanvas.width)) : 1;
    }
    phZoom = Math.max(0.2, Math.min(6.0, phZoom * (delta > 0 ? 1.2 : 1 / 1.2)));
    applyPhotoZoom();

    // Adjust scroll so the exact image pixel under the cursor stays pinned in place
    const newRect = phCanvas.getBoundingClientRect();
    const curTargetX = newRect.left + fx * newRect.width;
    const curTargetY = newRect.top + fy * newRect.height;
    box.scrollLeft += curTargetX - (boxRect.left + viewX);
    box.scrollTop += curTargetY - (boxRect.top + viewY);
  }

  $("btnPhZoomIn").onclick = () => stepPhotoZoom(1);
  $("btnPhZoomOut").onclick = () => stepPhotoZoom(-1);
  $("btnPhZoomFit").onclick = () => { phZoom = 0; applyPhotoZoom(); };
  $("phStageBody").addEventListener("wheel", (e) => {
    if (!phBaseCanvas) return;
    e.preventDefault();
    stepPhotoZoom(e.deltaY < 0 ? 1 : -1, e.clientX, e.clientY);
  }, { passive: false });

  function updatePhotoCursor() {
    if (!phBaseCanvas) return;
    const canLeftPan = phZoom > 0 && (phSpaceHeld || phActiveTab === "adjust" || phActiveTab === "indexed" || phActiveTab === "frame" || (phActiveTab === "draw" && phDrawTool === "none"));
    if (phPan) phCanvas.style.cursor = "grabbing";
    else if (phSpaceHeld || canLeftPan) phCanvas.style.cursor = "grab";
    else if (phActiveTab === "draw" && phDrawTool !== "none") phCanvas.style.cursor = "crosshair";
    else phCanvas.style.cursor = "default";
  }

  // Pan zoomed photo: Middle-mouse drag (any tool), Space + drag (any tool), or Left-drag when Pointer / Adjust / Indexed / Frame is active
  $("phStageBody").addEventListener("pointerdown", (e) => {
    if (!phBaseCanvas) return;
    const isMiddle = e.button === 1;
    const isLeftPan = e.button === 0 && (phSpaceHeld || (phZoom > 0 && (phActiveTab === "adjust" || phActiveTab === "indexed" || phActiveTab === "frame" || (phActiveTab === "draw" && phDrawTool === "none"))));
    if (!isMiddle && !isLeftPan) return;
    e.preventDefault();
    e.stopPropagation();
    const box = $("phStageBody");
    phPan = { x: e.clientX, y: e.clientY, sl: box.scrollLeft, st: box.scrollTop };
    box.setPointerCapture(e.pointerId);
    updatePhotoCursor();
  }, true);

  window.addEventListener("pointermove", (e) => {
    if (!phPan) return;
    const box = $("phStageBody");
    box.scrollLeft = phPan.sl - (e.clientX - phPan.x);
    box.scrollTop = phPan.st - (e.clientY - phPan.y);
  });
  window.addEventListener("pointerup", () => {
    if (phPan) { phPan = null; updatePhotoCursor(); }
  });
  window.addEventListener("keyup", (e) => {
    if (e.code === "Space" && phSpaceHeld) { phSpaceHeld = false; updatePhotoCursor(); }
  });

  function loadPhotoFromImage(img, name = "Photo") {
    phName = fileStemOf(name);
    phBaseCanvas = document.createElement("canvas");
    phBaseCanvas.width = img.naturalWidth || img.width;
    phBaseCanvas.height = img.naturalHeight || img.height;
    phBaseCanvas.getContext("2d").drawImage(img, 0, 0);
    phHistory = []; phRedo = [];
    phZoom = 0;
    phFloatText = null;
    $("phTextActions").style.display = "none";
    resetPhotoSliders(false);
    resetFrameControls(false);
    pushPhHistory();
    $("phEmpty").style.display = "none";
    $("phCanvasStage").classList.add("show");
    $("phZoomControls").style.display = "flex";
    $("btnPhCopy").disabled = false;
    $("btnPhSave").disabled = false;
    $("btnPhReset").disabled = false;
    $("btnPhCompare").disabled = false;
    renderPhoto();
    applyPhotoZoom();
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
    $("sHue").value = 0; $("vHue").textContent = "0°";
    $("sWarm").value = 0; $("vWarm").textContent = "0";
    $("sSharp").value = 0; $("vSharp").textContent = "0%";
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
  $("btnPhCompare").onpointerdown = () => { phCompareOrig = true; renderPhoto(); };
  window.addEventListener("pointerup", () => { if (phCompareOrig) { phCompareOrig = false; renderPhoto(); } });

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
    phActiveTab = b.dataset.pt;
    document.querySelectorAll("#phTabSeg .seg-btn").forEach((x) => x.classList.toggle("active", x === b));
    $("phTabAdjust").style.display = phActiveTab === "adjust" ? "flex" : "none";
    $("phTabIndexed").style.display = phActiveTab === "indexed" ? "flex" : "none";
    $("phTabCrop").style.display = phActiveTab === "crop" ? "flex" : "none";
    $("phTabDraw").style.display = phActiveTab === "draw" ? "flex" : "none";
    $("phTabFrame").style.display = phActiveTab === "frame" ? "flex" : "none";
    $("phCropOverlay").classList.toggle("show", phActiveTab === "crop" && !!phBaseCanvas);
    if (phActiveTab === "crop") phCrop.render();
    renderPhoto();
    updatePhotoCursor();
  });

  // Frame / Screenshot Beautifier & White Caption Bar controls
  function resetFrameControls(doRender = true) {
    phFrameBg = "none";
    document.querySelectorAll("#phFrameBgs .bg-swatch-grad").forEach((x) => x.classList.toggle("active", x.dataset.fb === "none"));
    $("sFrmPad").value = 0; $("vFrmPad").textContent = "0 px";
    $("sFrmRad").value = 14; $("vFrmRad").textContent = "14 px";
    $("sFrmShad").value = 55; $("vFrmShad").textContent = "55%";
    $("phWhiteBarTxt").value = "";
    if (doRender) renderPhoto();
  }
  $("phWhiteBarTxt").oninput = () => renderPhoto();
  $("phFrameBgs").addEventListener("click", (e) => {
    const b = e.target.closest("[data-fb]");
    if (!b) return;
    document.querySelectorAll("#phFrameBgs .bg-swatch-grad").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    phFrameBg = b.dataset.fb;
    if (phFrameBg !== "none" && parseInt($("sFrmPad").value, 10) === 0) {
      $("sFrmPad").value = 48;
      $("vFrmPad").textContent = "48 px";
    } else if (phFrameBg === "none") {
      $("sFrmPad").value = 0;
      $("vFrmPad").textContent = "0 px";
    }
    renderPhoto();
  });
  $("phFrameCustomColor").oninput = () => {
    phFrameCustom = $("phFrameCustomColor").value;
    phFrameBg = "custom";
    document.querySelectorAll("#phFrameBgs .bg-swatch-grad").forEach((x) => x.classList.remove("active"));
    if (parseInt($("sFrmPad").value, 10) === 0) {
      $("sFrmPad").value = 48;
      $("vFrmPad").textContent = "48 px";
    }
    renderPhoto();
  };
  $("sFrmPad").oninput = () => {
    $("vFrmPad").textContent = $("sFrmPad").value + " px";
    if (parseInt($("sFrmPad").value, 10) > 0 && phFrameBg === "none") {
      phFrameBg = "slate";
      document.querySelectorAll("#phFrameBgs .bg-swatch-grad").forEach((x) => x.classList.toggle("active", x.dataset.fb === "slate"));
    }
    renderPhoto();
  };
  $("sFrmRad").oninput = () => { $("vFrmRad").textContent = $("sFrmRad").value + " px"; renderPhoto(); };
  $("sFrmShad").oninput = () => { $("vFrmShad").textContent = $("sFrmShad").value + "%"; renderPhoto(); };
  $("btnPhClearFrame").onclick = () => resetFrameControls(true);
  $("btnPhApplyFrame").onclick = () => {
    if (!phBaseCanvas) return;
    renderPhoto(true);
    const baked = document.createElement("canvas");
    baked.width = phCanvas.width; baked.height = phCanvas.height;
    baked.getContext("2d").drawImage(phCanvas, 0, 0);
    phBaseCanvas = baked;
    resetPhotoSliders(false);
    resetFrameControls(false);
    pushPhHistory();
    renderPhoto();
    toast("Frame applied");
  };

  [["sBright", "vBright", "%"], ["sCont", "vCont", "%"], ["sSat", "vSat", "%"], ["sHue", "vHue", "°"], ["sWarm", "vWarm", ""], ["sSharp", "vSharp", "%"], ["sBlur", "vBlur", " px"], ["sVig", "vVig", "%"]].forEach(([sid, vid, unit]) => {
    $(sid).oninput = () => { $(vid).textContent = $(sid).value + unit; renderPhoto(); };
  });
  $("btnFxGray").onclick = () => { phFx.gray = !phFx.gray; $("btnFxGray").classList.toggle("active", phFx.gray); renderPhoto(); };
  $("btnFxSepia").onclick = () => { phFx.sepia = !phFx.sepia; $("btnFxSepia").classList.toggle("active", phFx.sepia); renderPhoto(); };
  $("btnFxInvert").onclick = () => { phFx.invert = !phFx.invert; $("btnFxInvert").classList.toggle("active", phFx.invert); renderPhoto(); };

  // Indexed Color UI bindings
  $("idxColors").oninput = () => { $("idxColorsNum").value = $("idxColors").value; renderPhoto(); };
  $("idxColorsNum").oninput = () => { $("idxColors").value = Math.max(2, Math.min(256, parseInt($("idxColorsNum").value, 10) || 2)); renderPhoto(); };
  $("idxAmount").oninput = () => { $("vIdxAmt").textContent = $("idxAmount").value + "%"; renderPhoto(); };
  ["idxPalette", "idxForced", "idxDither", "chkIdxTrans", "chkIdxPreview"].forEach((id) => { $(id).onchange = renderPhoto; });
  $("btnIdxApply").onclick = () => {
    if (!phBaseCanvas) return;
    // Bake current indexed output into phBaseCanvas so Undo works cleanly
    const prevPreview = $("chkIdxPreview").checked;
    $("chkIdxPreview").checked = true;
    renderPhoto();
    phBaseCanvas.getContext("2d").clearRect(0, 0, phBaseCanvas.width, phBaseCanvas.height);
    phBaseCanvas.getContext("2d").drawImage(phCanvas, 0, 0);
    $("chkIdxPreview").checked = false;
    resetPhotoSliders(false);
    pushPhHistory();
    renderPhoto();
    $("chkIdxPreview").checked = prevPreview;
    toast("Applied Indexed Color");
  };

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

  // Photo Draw / Shapes / Fixed Arrow / Eyedropper / Redact
  $("phDrawTools").addEventListener("click", (e) => {
    const b = e.target.closest("[data-dt]");
    if (!b) return;
    document.querySelectorAll("#phDrawTools .chip").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    phDrawTool = b.dataset.dt;
    $("phTextRow").style.display = phDrawTool === "text" ? "flex" : "none";
    $("phWandRow").style.display = phDrawTool === "wand" ? "flex" : "none";
    updatePhotoCursor();
  });
  $("sWandTol").oninput = () => $("vWandTol").textContent = $("sWandTol").value;
  $("phColors").addEventListener("click", (e) => {
    const b = e.target.closest("[data-c]");
    if (!b) return;
    document.querySelectorAll("#phColors .swatch").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    phDrawColor = b.dataset.c;
    $("phColorPicker").value = phDrawColor;
    if (phFloatText) renderPhoto();
  });
  $("phColorPicker").oninput = () => {
    phDrawColor = $("phColorPicker").value;
    document.querySelectorAll("#phColors .swatch").forEach((x) => x.classList.remove("active"));
    if (phFloatText) renderPhoto();
  };
  $("sDrawSize").oninput = () => { $("vDrawSize").textContent = $("sDrawSize").value + " px"; if (phFloatText) renderPhoto(); };
  $("sDrawAlpha").oninput = () => { $("vDrawAlpha").textContent = $("sDrawAlpha").value + "%"; if (phFloatText) renderPhoto(); };
  $("phCaptionTxt").oninput = () => { if (phFloatText) renderPhoto(); };
  $("btnPhStampText").onclick = stampFloatingText;
  $("btnPhCancelText").onclick = cancelFloatingText;

  function canvasPt(e) {
    const r = phCanvas.getBoundingClientRect();
    return {
      x: (e.clientX - r.left) * (phCanvas.width / r.width) - phContentOffX,
      y: (e.clientY - r.top) * (phCanvas.height / r.height) - phContentOffY,
    };
  }

  // FIXED ARROW: shaft stops cleanly at the base of the arrowhead triangle so it NEVER pokes through!
  function drawArrow(ctx, x1, y1, x2, y2, size, color) {
    const dx = x2 - x1, dy = y2 - y1;
    const dist = Math.hypot(dx, dy);
    if (dist < 2) return;
    const ang = Math.atan2(dy, dx);
    const headLen = Math.min(dist * 0.65, Math.max(16, size * 3.1));
    const headHalfW = headLen * 0.56;
    const shaftEndX = x2 - Math.cos(ang) * (headLen * 0.78);
    const shaftEndY = y2 - Math.sin(ang) * (headLen * 0.78);

    ctx.save();
    ctx.strokeStyle = color;
    ctx.fillStyle = color;
    ctx.lineWidth = size;
    ctx.lineCap = "round";
    if (dist > headLen * 0.85) {
      ctx.beginPath();
      ctx.moveTo(x1, y1);
      ctx.lineTo(shaftEndX, shaftEndY);
      ctx.stroke();
    }
    const baseX = x2 - Math.cos(ang) * headLen;
    const baseY = y2 - Math.sin(ang) * headLen;
    const perpX = -Math.sin(ang) * headHalfW;
    const perpY = Math.cos(ang) * headHalfW;
    ctx.beginPath();
    ctx.moveTo(x2, y2);
    ctx.lineTo(baseX + perpX, baseY + perpY);
    ctx.lineTo(baseX - perpX, baseY - perpY);
    ctx.closePath();
    ctx.fill();
    ctx.restore();
  }

  function pixelateRect(ctx, x, y, w, h, block) {
    if (w < 2 || h < 2) return;
    const sw = Math.max(2, Math.round(w / block)), sh = Math.max(2, Math.round(h / block));
    const tmp = document.createElement("canvas");
    tmp.width = sw; tmp.height = sh;
    tmp.getContext("2d").drawImage(ctx.canvas, x, y, w, h, 0, 0, sw, sh);
    ctx.save();
    ctx.imageSmoothingEnabled = false;
    ctx.drawImage(tmp, 0, 0, sw, sh, x, y, w, h);
    ctx.restore();
  }

  phCanvas.addEventListener("pointerdown", (e) => {
    if (!phBaseCanvas || phDrawTool === "none") return;
    const pt = canvasPt(e);
    const sz = parseInt($("sDrawSize").value, 10) || 8;
    const alpha = (parseInt($("sDrawAlpha").value, 10) || 100) / 100;
    const bctx = phBaseCanvas.getContext("2d");

    if (phDrawTool === "wand") {
      const sx = Math.max(0, Math.min(phBaseCanvas.width - 1, Math.floor(pt.x)));
      const sy = Math.max(0, Math.min(phBaseCanvas.height - 1, Math.floor(pt.y)));
      const w = phBaseCanvas.width, h = phBaseCanvas.height;
      const imgData = bctx.getImageData(0, 0, w, h);
      const d = imgData.data;
      const si = (sy * w + sx) * 4;
      const tr = d[si], tg = d[si + 1], tb = d[si + 2], ta = d[si + 3];
      if (ta === 0) return;
      const tol = parseInt($("sWandTol").value, 10) || 32;
      const maxDistSq = tol * tol * 3;
      const match = (idx) => {
        if (d[idx + 3] === 0) return false;
        const dr = d[idx] - tr, dg = d[idx + 1] - tg, db = d[idx + 2] - tb;
        return (dr * dr + dg * dg + db * db) <= maxDistSq;
      };
      if ($("chkWandContig").checked) {
        const seen = new Uint8Array(w * h);
        const stack = [sy * w + sx];
        seen[sy * w + sx] = 1;
        while (stack.length) {
          const p = stack.pop();
          const idx = p * 4;
          if (!match(idx)) continue;
          d[idx + 3] = 0;
          const x = p % w, y = (p - x) / w;
          if (x > 0 && !seen[p - 1]) { seen[p - 1] = 1; stack.push(p - 1); }
          if (x < w - 1 && !seen[p + 1]) { seen[p + 1] = 1; stack.push(p + 1); }
          if (y > 0 && !seen[p - w]) { seen[p - w] = 1; stack.push(p - w); }
          if (y < h - 1 && !seen[p + w]) { seen[p + w] = 1; stack.push(p + w); }
        }
      } else {
        for (let i = 0; i < d.length; i += 4) {
          if (match(i)) d[i + 3] = 0;
        }
      }
      bctx.putImageData(imgData, 0, 0);
      pushPhHistory();
      renderPhoto();
      toast("Background removed");
      return;
    }

    if (phDrawTool === "eyedrop") {
      const px = phCtx.getImageData(Math.floor(pt.x + phContentOffX), Math.floor(pt.y + phContentOffY), 1, 1).data;
      const hex = "#" + [px[0], px[1], px[2]].map((n) => n.toString(16).padStart(2, "0")).join("");
      phDrawColor = hex;
      $("phColorPicker").value = hex;
      if (phFloatText) renderPhoto();
      toast(`Picked color ${hex.toUpperCase()}`);
      return;
    }

    if (phDrawTool === "text") {
      if (
        phFloatText &&
        Math.abs(pt.x - phFloatText.x) <= (phFloatText.boxW || 120) / 2 + 12 &&
        Math.abs(pt.y - phFloatText.y) <= (phFloatText.boxH || 60) / 2 + 12
      ) {
        phTextDrag = { dx: pt.x - phFloatText.x, dy: pt.y - phFloatText.y };
      } else {
        phFloatText = { x: pt.x, y: pt.y, boxW: 120, boxH: 48 };
        phTextDrag = { dx: 0, dy: 0 };
        $("phTextActions").style.display = "flex";
      }
      phCanvas.setPointerCapture(e.pointerId);
      renderPhoto();
      return;
    }

    phDrawing = true;
    phStart = pt;
    phSnap = document.createElement("canvas");
    phSnap.width = phBaseCanvas.width; phSnap.height = phBaseCanvas.height;
    phSnap.getContext("2d").drawImage(phBaseCanvas, 0, 0);
    phCanvas.setPointerCapture(e.pointerId);
    if (phDrawTool === "brush") {
      bctx.save();
      bctx.globalAlpha = alpha;
      bctx.beginPath(); bctx.moveTo(pt.x, pt.y);
      bctx.strokeStyle = phDrawColor; bctx.lineWidth = sz; bctx.lineCap = "round"; bctx.lineJoin = "round";
    }
  });

  phCanvas.addEventListener("pointermove", (e) => {
    if (phTextDrag && phFloatText && phBaseCanvas) {
      const pt = canvasPt(e);
      phFloatText.x = Math.max(0, Math.min(phBaseCanvas.width, pt.x - phTextDrag.dx));
      phFloatText.y = Math.max(0, Math.min(phBaseCanvas.height, pt.y - phTextDrag.dy));
      renderPhoto();
      return;
    }
    if (!phDrawing || !phBaseCanvas) return;
    const pt = canvasPt(e);
    const sz = parseInt($("sDrawSize").value, 10) || 8;
    const alpha = (parseInt($("sDrawAlpha").value, 10) || 100) / 100;
    const bctx = phBaseCanvas.getContext("2d");
    if (phDrawTool === "brush") {
      bctx.lineTo(pt.x, pt.y); bctx.stroke();
      renderPhoto();
    } else {
      bctx.clearRect(0, 0, phBaseCanvas.width, phBaseCanvas.height);
      bctx.drawImage(phSnap, 0, 0);
      const x = Math.min(phStart.x, pt.x), y = Math.min(phStart.y, pt.y);
      const w = Math.abs(pt.x - phStart.x), h = Math.abs(pt.y - phStart.y);
      bctx.save();
      bctx.globalAlpha = alpha;
      if (phDrawTool === "line") {
        bctx.strokeStyle = phDrawColor; bctx.lineWidth = sz; bctx.lineCap = "round";
        bctx.beginPath(); bctx.moveTo(phStart.x, phStart.y); bctx.lineTo(pt.x, pt.y); bctx.stroke();
      } else if (phDrawTool === "rect") {
        bctx.strokeStyle = phDrawColor; bctx.lineWidth = sz; bctx.strokeRect(x, y, w, h);
      } else if (phDrawTool === "fillrect") {
        bctx.fillStyle = phDrawColor; bctx.fillRect(x, y, w, h);
      } else if (phDrawTool === "ellipse") {
        bctx.strokeStyle = phDrawColor; bctx.lineWidth = sz;
        bctx.beginPath(); bctx.ellipse(x + w / 2, y + h / 2, Math.max(1, w / 2), Math.max(1, h / 2), 0, 0, Math.PI * 2); bctx.stroke();
      } else if (phDrawTool === "arrow") {
        drawArrow(bctx, phStart.x, phStart.y, pt.x, pt.y, sz, phDrawColor);
      } else if (phDrawTool === "censor") {
        pixelateRect(bctx, x, y, w, h, Math.max(8, sz * 1.8));
      }
      bctx.restore();
      renderPhoto();
    }
  });
  window.addEventListener("pointerup", () => {
    if (phTextDrag) phTextDrag = null;
    if (phDrawing) {
      if (phDrawTool === "brush" && phBaseCanvas) phBaseCanvas.getContext("2d").restore();
      phDrawing = false;
      pushPhHistory();
    }
  });

  function exportCanvasDataUrl(canvas, fmt) {
    const mime = fmt === "jpg" ? "image/jpeg" : fmt === "webp" ? "image/webp" : "image/png";
    return canvas.toDataURL(mime, 0.92);
  }
  $("btnPhCopy").onclick = async () => {
    if (!phBaseCanvas) return;
    renderPhoto(true);
    const dataB64 = phCanvas.toDataURL("image/png");
    renderPhoto(false);
    await invoke("copy_canvas_image", { dataB64 });
    toast("Copied image to clipboard");
  };
  $("btnPhSave").onclick = async () => {
    if (!phBaseCanvas) return;
    const ext = $("phFmt").value;
    renderPhoto(true);
    const dataB64 = exportCanvasDataUrl(phCanvas, ext);
    renderPhoto(false);
    const res = await invoke("save_canvas_image", {
      dataB64,
      stem: phName + "_edited",
      ext,
      copyClipboard: false,
    });
    showResult(res);
    toast("Photo saved!");
  };

  // ==================== 6. COLLAGE MAKER (INTERACTIVE PAN, ZOOM & CENTERING) ====================
  const colCanvas = $("colCanvas");
  const colCtx = colCanvas.getContext("2d");
  let colImgs = [], colLayout = "2x1", colAspect = 1, colBg = "#1e1f22", colSwapIdx = -1, colSelIdx = -1;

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

  function updateColCellPanel() {
    const panel = $("colCellPanel");
    const item = colImgs[colSelIdx];
    if (!item) { panel.style.display = "none"; return; }
    panel.style.display = "flex";
    $("colCellTitle").textContent = `Selected Cell #${colSelIdx + 1}`;
    $("colCellZoom").value = item.zoom;
    $("colCellZoomVal").textContent = item.zoom.toFixed(2) + "x";
    $("btnColCellFit").textContent = item.fit === "contain" ? "Fit: Full" : "Fit: Fill";
  }

  function getCollageCellRects(cw, ch, gap) {
    const cells = LAYOUTS[colLayout] || LAYOUTS["2x2"];
    return cells.map(([rx, ry, rw, rh]) => ({
      x: rx * cw + gap / 2,
      y: ry * ch + gap / 2,
      w: rw * cw - gap,
      h: rh * ch - gap,
    }));
  }

  function renderCollage(forExport = false) {
    const has = colImgs.length > 0;
    $("colEmpty").style.display = has ? "none" : "flex";
    $("colCanvasStage").classList.toggle("show", has);
    $("colStrip").style.display = has ? "flex" : "none";
    $("btnColCopy").disabled = !has;
    $("btnColSave").disabled = !has;
    if (!has) { updateColCellPanel(); return; }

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
    const rects = getCollageCellRects(cw, ch, gap);

    rects.forEach(({ x, y, w, h }, idx) => {
      if (w <= 2 || h <= 2) return;
      colCtx.save();
      roundedRectPath(colCtx, x, y, w, h, rad);
      colCtx.clip();
      const item = colImgs[idx];
      if (item && item.img) {
        const im = item.img;
        const rot90 = (item.rot % 180) !== 0;
        const srcW = rot90 ? im.naturalHeight : im.naturalWidth;
        const srcH = rot90 ? im.naturalWidth : im.naturalHeight;
        const baseScale = item.fit === "contain" ? Math.min(w / srcW, h / srcH) : Math.max(w / srcW, h / srcH);
        const scale = baseScale * item.zoom;
        const dw = im.naturalWidth * scale;
        const dh = im.naturalHeight * scale;
        const cx = x + w / 2 + item.panX * w;
        const cy = y + h / 2 + item.panY * h;
        colCtx.translate(cx, cy);
        if (item.rot) colCtx.rotate((item.rot * Math.PI) / 180);
        if (item.flipH) colCtx.scale(-1, 1);
        colCtx.drawImage(im, -dw / 2, -dh / 2, dw, dh);
      } else {
        colCtx.fillStyle = "rgba(255,255,255,0.05)";
        colCtx.fillRect(x, y, w, h);
      }
      colCtx.restore();

      if (!forExport && idx === colSelIdx && colImgs[idx]) {
        colCtx.save();
        roundedRectPath(colCtx, x + 3, y + 3, w - 6, h - 6, Math.max(0, rad - 2));
        colCtx.strokeStyle = themeBrandHex();
        colCtx.lineWidth = 6;
        colCtx.stroke();
        colCtx.restore();
      }
    });
    updateColCellPanel();
  }

  // Interactive drag-to-pan & scroll-to-zoom directly on collage cells!
  let colDrag = null;
  function hitCollageCell(e) {
    const r = colCanvas.getBoundingClientRect();
    const cx = (e.clientX - r.left) * (colCanvas.width / r.width);
    const cy = (e.clientY - r.top) * (colCanvas.height / r.height);
    const gap = parseInt($("colGap").value, 10) * 2;
    const rects = getCollageCellRects(colCanvas.width, colCanvas.height, gap);
    for (let i = 0; i < rects.length; i++) {
      const c = rects[i];
      if (cx >= c.x && cx <= c.x + c.w && cy >= c.y && cy <= c.y + c.h) {
        return { idx: i, cell: c };
      }
    }
    return null;
  }

  colCanvas.style.cursor = "grab";
  colCanvas.addEventListener("pointerdown", (e) => {
    const hit = hitCollageCell(e);
    if (!hit || !colImgs[hit.idx]) return;
    colSelIdx = hit.idx;
    const item = colImgs[hit.idx];
    colDrag = {
      idx: hit.idx,
      cellW: hit.cell.w,
      cellH: hit.cell.h,
      startX: e.clientX,
      startY: e.clientY,
      origPanX: item.panX,
      origPanY: item.panY,
    };
    colCanvas.style.cursor = "grabbing";
    colCanvas.setPointerCapture(e.pointerId);
    renderCollage();
  });
  colCanvas.addEventListener("pointermove", (e) => {
    if (!colDrag) return;
    const item = colImgs[colDrag.idx];
    if (!item) return;
    const r = colCanvas.getBoundingClientRect();
    const scaleX = colCanvas.width / Math.max(1, r.width);
    const scaleY = colCanvas.height / Math.max(1, r.height);
    const dx = ((e.clientX - colDrag.startX) * scaleX) / colDrag.cellW;
    const dy = ((e.clientY - colDrag.startY) * scaleY) / colDrag.cellH;
    item.panX = Math.max(-1.2, Math.min(1.2, colDrag.origPanX + dx));
    item.panY = Math.max(-1.2, Math.min(1.2, colDrag.origPanY + dy));
    renderCollage();
  });
  window.addEventListener("pointerup", () => {
    if (colDrag) { colDrag = null; colCanvas.style.cursor = "grab"; }
  });
  colCanvas.addEventListener("wheel", (e) => {
    const hit = hitCollageCell(e);
    if (!hit || !colImgs[hit.idx]) return;
    e.preventDefault();
    colSelIdx = hit.idx;
    const item = colImgs[hit.idx];
    item.zoom = Math.max(1.0, Math.min(3.0, item.zoom + (e.deltaY < 0 ? 0.1 : -0.1)));
    renderCollage();
  }, { passive: false });

  $("colCellZoom").oninput = () => {
    const item = colImgs[colSelIdx];
    if (!item) return;
    item.zoom = parseFloat($("colCellZoom").value) || 1;
    renderCollage();
  };
  $("btnColCenterCell").onclick = () => {
    const item = colImgs[colSelIdx];
    if (!item) return;
    item.panX = 0; item.panY = 0; item.zoom = 1; item.rot = 0; item.flipH = false;
    renderCollage();
  };
  $("btnColCellFit").onclick = () => {
    const item = colImgs[colSelIdx];
    if (!item) return;
    item.fit = item.fit === "contain" ? "cover" : "contain";
    item.panX = 0; item.panY = 0;
    renderCollage();
  };
  $("btnColCellRot").onclick = () => {
    const item = colImgs[colSelIdx];
    if (!item) return;
    item.rot = (item.rot + 90) % 360;
    renderCollage();
  };
  $("btnColCellFlip").onclick = () => {
    const item = colImgs[colSelIdx];
    if (!item) return;
    item.flipH = !item.flipH;
    renderCollage();
  };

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
        colImgs.push({ path: p, src, img, panX: 0, panY: 0, zoom: 1, rot: 0, flipH: false, fit: "cover" });
        if (colSelIdx === -1) colSelIdx = 0;
        if (colImgs.length === 3 && colLayout === "2x1") colLayout = "3x1";
        else if (colImgs.length === 4 && (colLayout === "2x1" || colLayout === "3x1" || colLayout === "1+2")) colLayout = "2x2";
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
  $("btnColClear").onclick = () => { colImgs = []; colSwapIdx = -1; colSelIdx = -1; renderColStrip(); renderCollage(); };
  $("colStrip").addEventListener("click", (e) => {
    const del = e.target.closest("[data-cdel]");
    if (del) { colImgs.splice(Number(del.dataset.cdel), 1); colSwapIdx = -1; colSelIdx = Math.min(colSelIdx, colImgs.length - 1); renderColStrip(); renderCollage(); return; }
    const item = e.target.closest("[data-ci]");
    if (!item) return;
    const idx = Number(item.dataset.ci);
    colSelIdx = idx;
    if (colSwapIdx === -1) { colSwapIdx = idx; }
    else if (colSwapIdx === idx) { colSwapIdx = -1; }
    else { [colImgs[colSwapIdx], colImgs[idx]] = [colImgs[idx], colImgs[colSwapIdx]]; colSwapIdx = -1; }
    renderColStrip();
    renderCollage();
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
    renderCollage(true);
    const dataB64 = colCanvas.toDataURL("image/png");
    renderCollage(false);
    await invoke("copy_canvas_image", { dataB64 });
    toast("Collage copied to clipboard");
  };
  $("btnColSave").onclick = async () => {
    const ext = $("colFmt").value;
    renderCollage(true);
    const dataB64 = exportCanvasDataUrl(colCanvas, ext);
    renderCollage(false);
    const res = await invoke("save_canvas_image", {
      dataB64,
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
    convCancelled = false;
    const fmt = $("convFmt").value;
    const quality = $("convQual").value;
    const maxH = parseInt($("convMaxH").value, 10) || 0;
    const stripMeta = $("chkConvStrip").checked;
    let doneCount = 0;
    const isImgTarget = ["png", "jpg", "webp", "bmp", "ico"].includes(fmt);

    const runOne = async (it) => {
      if (convCancelled) return;
      it.badge = "Converting..."; it.status = ""; renderConvList();
      try {
        const res = await invoke("run_convert_file", {
          req: { input_path: it.path, target_format: fmt, quality, max_height: maxH, strip_metadata: stripMeta },
        });
        it.status = "done";
        it.badge = fmtSize(res.size);
        it.detail = `${fmtSize(res.original_size)} → ${fmtSize(res.size)} (${res.filename})`;
        it.outPath = res.output_path;
        doneCount++;
      } catch (e) {
        it.status = "err";
        it.badge = String(e).includes("Cancelled") ? "Cancelled" : "Error";
        it.detail = String(e);
      }
      renderConvList();
    };

    if (isImgTarget && convQueue.length > 1) {
      setJob(true, 15, `Converting ${convQueue.length} images in parallel...`, false);
      await Promise.all(convQueue.map(runOne));
    } else {
      for (let i = 0; i < convQueue.length; i++) {
        if (convCancelled) break;
        setJob(true, Math.round((i / convQueue.length) * 100), `Converting ${convQueue[i].name} (${i + 1}/${convQueue.length})...`, true);
        await runOne(convQueue[i]);
      }
    }
    setJob(false);
    $("btnConvRun").disabled = false;
    toast(convCancelled ? `Cancelled (${doneCount} completed)` : `Converted ${doneCount}/${convQueue.length} files`);
  };

  // ==================== 8. SCREEN & REGION RECORDER ====================
  let recMode = "monitor", recFps = 30, recActive = false, recPaused = false;
  let recTimerId = null, recAccumSecs = 0, recSegStartedMs = 0, recLastPath = "";
  let recOverlayOpen = false, recBusy = false;

  function populateMonitors(list) {
    monitors = Array.isArray(list) ? list : [];
    const sel = $("recMonitorSel");
    if (!monitors.length) {
      sel.innerHTML = `<option value="0">Primary Display (1920×1080)</option>`;
    } else {
      sel.innerHTML = monitors.map((m, i) => `<option value="${i}">${esc(m.label)}</option>`).join("");
    }
    syncRecMonitorDefaults();
  }

  function selectedMonitor() {
    const idx = parseInt($("recMonitorSel").value, 10) || 0;
    return monitors[idx] || { x: 0, y: 0, width: 1920, height: 1080, label: "Primary Display (1920×1080)" };
  }

  function syncRecMonitorDefaults() {
    const m = selectedMonitor();
    if (recMode === "region") {
      const rw = Math.min(1280, m.width);
      const rh = Math.min(720, m.height);
      $("recW").value = rw;
      $("recH").value = rh;
      $("recX").value = m.x + Math.round((m.width - rw) / 2);
      $("recY").value = m.y + Math.round((m.height - rh) / 2);
    }
    updateRecSummary();
    pushOverlayRect();
  }

  function currentRecGeometry() {
    const m = selectedMonitor();
    if (recMode === "monitor") {
      return { x: m.x, y: m.y, width: m.width, height: m.height };
    }
    return {
      x: parseInt($("recX").value, 10) || 0,
      y: parseInt($("recY").value, 10) || 0,
      width: Math.max(160, parseInt($("recW").value, 10) || 1280),
      height: Math.max(100, parseInt($("recH").value, 10) || 720),
    };
  }

  function updateRecSummary() {
    if (recActive) return;
    const g = currentRecGeometry();
    const label = recMode === "monitor" ? selectedMonitor().label : `Region ${g.width}×${g.height} at (${g.x}, ${g.y})`;
    $("recSummaryText").textContent = `${label} · ${recFps} fps`;
  }

  function updateOverlayBtnLabel() {
    $("btnRecOverlayToggle").textContent = recOverlayOpen ? "Hide Capture Frame" : "Show Capture Frame";
  }

  async function openRecOverlay() {
    const g = currentRecGeometry();
    try {
      await invoke("show_rec_overlay", { x: g.x, y: g.y, width: g.width, height: g.height });
      recOverlayOpen = true;
      updateOverlayBtnLabel();
    } catch {}
  }

  function pushOverlayRect() {
    if (!recOverlayOpen) return;
    const g = currentRecGeometry();
    invoke("update_rec_overlay", { x: g.x, y: g.y, width: g.width, height: g.height }).catch(() => {});
  }

  function closeRecOverlay() {
    recOverlayOpen = false;
    updateOverlayBtnLabel();
    invoke("hide_rec_overlay").catch(() => {});
  }

  function syncRecButtonsState(disabled) {
    ["btnRecToggleMain", "btnRecToggleFoot", "btnRecPauseMain", "btnRecPauseFoot"].forEach((id) => {
      $(id).disabled = disabled;
    });
  }

  function setRecStateUI(active, paused = false, accumSecs = 0) {
    recActive = active;
    recPaused = paused;
    recAccumSecs = accumSecs;

    $("recDot").classList.toggle("live", active && !paused);
    $("recDot").classList.toggle("paused", active && paused);
    $("recStatusChip").textContent = !active ? "Ready" : paused ? "Paused" : "Recording";

    ["btnRecToggleMain", "btnRecToggleFoot"].forEach((id) => {
      const b = $(id);
      b.textContent = active ? "Stop Recording" : "Start Recording";
      b.classList.toggle("btn-danger", active);
      b.classList.toggle("btn-primary", !active);
    });
    ["btnRecPauseMain", "btnRecPauseFoot"].forEach((id) => {
      const b = $(id);
      b.style.display = active ? "inline-flex" : "none";
      b.textContent = paused ? "Resume" : "Pause";
      b.classList.toggle("btn-green", paused);
    });

    if (recTimerId) { clearInterval(recTimerId); recTimerId = null; }
    if (active && !paused) {
      recSegStartedMs = Date.now();
      $("recSummaryText").textContent = "Recording in progress — pause or stop anytime.";
      recTimerId = setInterval(() => {
        const total = recAccumSecs + (Date.now() - recSegStartedMs) / 1000;
        $("recTimerText").textContent = fmtTime(total);
      }, 100);
    } else if (active && paused) {
      $("recTimerText").textContent = fmtTime(recAccumSecs);
      $("recSummaryText").textContent = "Recording paused — press Resume to continue or Stop to save.";
    } else {
      $("recTimerText").textContent = "00:00.0";
      updateRecSummary();
    }
  }

  $("btnRecOverlayToggle").onclick = () => {
    if (recOverlayOpen) closeRecOverlay();
    else openRecOverlay();
  };

  $("recModeSeg").addEventListener("click", (e) => {
    const b = e.target.closest("[data-rm]");
    if (!b || recActive) return;
    recMode = b.dataset.rm;
    document.querySelectorAll("#recModeSeg .seg-btn").forEach((x) => x.classList.toggle("active", x === b));
    $("recRegionBox").style.display = recMode === "region" ? "flex" : "none";
    syncRecMonitorDefaults();
    if (recMode === "region") openRecOverlay();
    else closeRecOverlay();
  });
  $("recMonitorSel").onchange = syncRecMonitorDefaults;
  $("btnRecRefreshMon").onclick = async () => {
    try {
      const list = await invoke("list_monitors");
      populateMonitors(list);
      toast(`Found ${list.length} display(s)`);
    } catch {}
  };
  ["recX", "recY", "recW", "recH"].forEach((id) => {
    $(id).oninput = () => { updateRecSummary(); pushOverlayRect(); };
  });
  $("recSizePresets").addEventListener("click", (e) => {
    const b = e.target.closest("[data-rw]");
    if (!b) return;
    const m = selectedMonitor();
    const w = Math.min(parseInt(b.dataset.rw, 10), m.width);
    const h = Math.min(parseInt(b.dataset.rh, 10), m.height);
    $("recW").value = w;
    $("recH").value = h;
    $("recX").value = m.x + Math.round((m.width - w) / 2);
    $("recY").value = m.y + Math.round((m.height - h) / 2);
    updateRecSummary();
    pushOverlayRect();
  });
  $("recFpsGrid").addEventListener("click", (e) => {
    const b = e.target.closest("[data-rfps]");
    if (!b || recActive) return;
    document.querySelectorAll("#recFpsGrid .chip").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    recFps = parseInt(b.dataset.rfps, 10) || 30;
    updateRecSummary();
  });

  async function startRecording() {
    if (recActive || recBusy) return;
    if (!ffReady) { toast("Install the video engine first"); return; }
    recBusy = true;
    syncRecButtonsState(true);
    const g = currentRecGeometry();
    const showFrame = $("chkRecShowOverlay").checked || recMode === "region" || recOverlayOpen;
    try {
      await invoke("start_screen_record", {
        req: { x: g.x, y: g.y, width: g.width, height: g.height, fps: recFps },
        showFrame,
      });
      if (showFrame) { recOverlayOpen = true; updateOverlayBtnLabel(); }
      $("recPreviewWrap").classList.remove("show");
      setRecStateUI(true, false, 0);
    } catch (e) {
      toast("Recorder error: " + e);
    } finally {
      recBusy = false;
      syncRecButtonsState(false);
    }
  }

  async function pauseRecording() {
    if (!recActive || recPaused || recBusy) return;
    recBusy = true;
    syncRecButtonsState(true);
    $("recStatusChip").textContent = "Pausing...";
    try {
      const secs = await invoke("pause_screen_record");
      setRecStateUI(true, true, secs);
    } catch (e) {
      toast("Pause error: " + e);
    } finally {
      recBusy = false;
      syncRecButtonsState(false);
    }
  }

  async function resumeRecording() {
    if (!recActive || !recPaused || recBusy) return;
    recBusy = true;
    syncRecButtonsState(true);
    $("recStatusChip").textContent = "Resuming...";
    try {
      const secs = await invoke("resume_screen_record");
      setRecStateUI(true, false, secs);
    } catch (e) {
      toast("Resume error: " + e);
    } finally {
      recBusy = false;
      syncRecButtonsState(false);
    }
  }

  async function stopRecording() {
    if (!recActive || recBusy) return;
    recBusy = true;
    syncRecButtonsState(true);
    $("recStatusChip").textContent = "Finalizing...";
    try {
      const res = await invoke("stop_screen_record");
      setRecStateUI(false, false, 0);
      if (recMode === "monitor") closeRecOverlay();
      recLastPath = res.output_path;
      showResult(res);
      $("recPreviewVid").src = convertFileSrc(res.output_path) + "?t=" + Date.now();
      $("recPreviewVid").load();
      $("recPreviewWrap").classList.add("show");
      $("btnRecToTrim").style.display = "inline-flex";
      $("btnRecToGif").style.display = "inline-flex";
      $("btnRecToCompress").style.display = "inline-flex";
      toast("Recording saved!");
    } catch (e) {
      setRecStateUI(false, false, 0);
      toast("Stop error: " + e);
    } finally {
      recBusy = false;
      syncRecButtonsState(false);
    }
  }

  const toggleRec = () => (recActive ? stopRecording() : startRecording());
  const togglePause = () => (recPaused ? resumeRecording() : pauseRecording());
  $("btnRecToggleMain").onclick = toggleRec;
  $("btnRecToggleFoot").onclick = toggleRec;
  $("btnRecPauseMain").onclick = togglePause;
  $("btnRecPauseFoot").onclick = togglePause;
  $("btnRecToTrim").onclick = () => { if (recLastPath) { switchTool("trim"); loadTrimVideo(recLastPath); } };
  $("btnRecToGif").onclick = () => { if (recLastPath) { switchTool("gif"); loadGifVideo(recLastPath); } };
  $("btnRecToCompress").onclick = () => { if (recLastPath) { switchTool("discord"); loadDiscordVideo(recLastPath); } };

  listen("rec-region-changed", (ev) => {
    const d = ev.payload || {};
    if (recMode !== "region") {
      recMode = "region";
      document.querySelectorAll("#recModeSeg .seg-btn").forEach((x) => x.classList.toggle("active", x.dataset.rm === "region"));
      $("recRegionBox").style.display = "flex";
    }
    if (typeof d.x === "number") $("recX").value = d.x;
    if (typeof d.y === "number") $("recY").value = d.y;
    if (typeof d.width === "number") $("recW").value = d.width;
    if (typeof d.height === "number") $("recH").value = d.height;
    updateRecSummary();
  });

  listen("rec-overlay-action", (ev) => {
    const act = ev.payload?.action;
    if (act === "start") startRecording();
    else if (act === "pause") pauseRecording();
    else if (act === "resume") resumeRecording();
    else if (act === "stop") stopRecording();
    else if (act === "close") closeRecOverlay();
  });

  // ==================== 9. MEDIA LINK DOWNLOADER ====================
  let dlPreset = "best_mp4", dlLastPath = "";

  $("dlPresets").addEventListener("click", (e) => {
    const b = e.target.closest("[data-dlp]");
    if (!b) return;
    document.querySelectorAll("#dlPresets .discord-preset").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    dlPreset = b.dataset.dlp;
  });
  $("btnDlPaste").onclick = async () => {
    try {
      const txt = await navigator.clipboard.readText();
      if (txt) $("dlUrlInput").value = txt.trim();
    } catch { toast("Use Ctrl+V to paste link"); }
  };

  async function runLinkDownload() {
    const url = ($("dlUrlInput").value || "").trim();
    if (!url) { toast("Paste a media link first"); return; }
    if (!ytReady) {
      await triggerDownloadYtdlp();
      if (!ytReady) return;
    }
    $("btnDlRun").disabled = true;
    setJob(true, 2, "Fetching media info...", true);
    try {
      const res = await invoke("run_ytdlp_download", {
        req: { url, preset: dlPreset },
      });
      dlLastPath = res.output_path;
      showResult(res);
      $("dlResName").textContent = res.filename;
      $("dlResMeta").textContent = fmtSize(res.size);
      $("dlResultBox").style.display = "flex";
      const isAudioOnly = /\.(mp3|wav|flac|m4a|ogg|opus)$/i.test(res.output_path);
      $("btnDlToTrim").style.display = isAudioOnly ? "none" : "inline-flex";
      $("btnDlToGif").style.display = isAudioOnly ? "none" : "inline-flex";
      $("btnDlToCompress").style.display = isAudioOnly ? "none" : "inline-flex";
      toast("Download complete!");
    } catch (e) {
      handleJobErr("Download error", e);
    } finally {
      setJob(false);
      $("btnDlRun").disabled = false;
    }
  }
  $("btnDlRun").onclick = runLinkDownload;
  $("dlUrlInput").addEventListener("keydown", (e) => { if (e.key === "Enter") runLinkDownload(); });
  $("btnDlReveal").onclick = () => { if (dlLastPath) invoke("reveal_file", { path: dlLastPath }); };
  $("btnDlToTrim").onclick = () => { if (dlLastPath) { switchTool("trim"); loadTrimVideo(dlLastPath); } };
  $("btnDlToGif").onclick = () => { if (dlLastPath) { switchTool("gif"); loadGifVideo(dlLastPath); } };
  $("btnDlToCompress").onclick = () => { if (dlLastPath) { switchTool("discord"); loadDiscordVideo(dlLastPath); } };
  $("btnDlToAudio").onclick = () => { if (dlLastPath) { switchTool("audio"); loadAudioFile(dlLastPath); } };

  // ==================== 10. PDF TOOLS ====================
  let pdfMode = "img2pdf", pdfItems = []; // items: { path, name, pages, size }

  function setPdfMode(m) {
    pdfMode = m;
    pdfItems = [];
    document.querySelectorAll("#pdfModeSeg .seg-btn").forEach((b) => b.classList.toggle("active", b.dataset.pm === m));
    $("pdfImgOpts").style.display = m === "img2pdf" ? "flex" : "none";
    $("pdfMergeOpts").style.display = m === "merge" ? "flex" : "none";
    $("pdfSplitOpts").style.display = m === "split" ? "flex" : "none";
    $("pdfEmptyTitle").textContent = m === "img2pdf"
      ? "Drop images to combine into a PDF"
      : m === "merge"
        ? "Drop 2 or more PDFs to merge"
        : "Drop a PDF to split or extract pages";
    $("pdfEmptySub").textContent = m === "img2pdf"
      ? "PNG, JPG, WebP, BMP — reorder pages before exporting"
      : m === "merge"
        ? "Combine multiple PDF documents in order"
        : "Extract page ranges like 1-3, 5, 8-10";
    $("btnPdfRun").textContent = m === "img2pdf" ? "Create PDF" : m === "merge" ? "Merge PDFs" : "Extract Pages";
    renderPdfList();
  }
  $("pdfModeSeg").addEventListener("click", (e) => { const b = e.target.closest("[data-pm]"); if (b) setPdfMode(b.dataset.pm); });

  function renderPdfList() {
    const has = pdfItems.length > 0;
    $("pdfEmpty").style.display = has ? "none" : "flex";
    $("pdfList").classList.toggle("show", has);
    $("pdfList").innerHTML = pdfItems.map((it, i) => `
      <div class="conv-row">
        <div style="min-width:0;flex:1">
          <div class="conv-name">${i + 1}. ${esc(it.name)}</div>
          <div class="conv-sub">${it.pages ? `${it.pages} page(s) · ${fmtSize(it.size)}` : esc(it.path)}</div>
        </div>
        <div class="row">
          ${pdfMode !== "split" && i > 0 ? `<button class="btn btn-sm" data-pup="${i}">↑</button>` : ""}
          ${pdfMode !== "split" && i < pdfItems.length - 1 ? `<button class="btn btn-sm" data-pdn="${i}">↓</button>` : ""}
          <button class="btn btn-sm" data-pdel="${i}">×</button>
        </div>
      </div>
    `).join("");

    if (pdfMode === "img2pdf") {
      $("btnPdfRun").disabled = pdfItems.length < 1;
    } else if (pdfMode === "merge") {
      const total = pdfItems.reduce((acc, x) => acc + (x.pages || 0), 0);
      $("pdfMergeSummary").innerHTML = pdfItems.length
        ? `<div><b>${pdfItems.length}</b> PDF file(s) · <b>${total}</b> total pages</div>`
        : `<div>Add 2 or more PDF files and arrange their order using the arrows.</div>`;
      $("btnPdfRun").disabled = pdfItems.length < 2;
    } else {
      const it = pdfItems[0];
      $("pdfSplitSummary").innerHTML = it
        ? `<div><b>${esc(it.name)}</b></div><div>Total pages: <b>${it.pages}</b> · Size: <b>${fmtSize(it.size)}</b></div>`
        : `<div>Select a PDF file to view total pages and extract specific ranges.</div>`;
      $("btnPdfRun").disabled = !it;
    }
  }

  async function addPdfPaths(paths) {
    if (pdfMode === "img2pdf") {
      const imgs = paths.filter(isStaticImagePath);
      if (!imgs.length) { toast("Drop image files (PNG, JPG, WebP, BMP)"); return; }
      imgs.forEach((p) => pdfItems.push({ path: p, name: fileNameOf(p), pages: 0, size: 0 }));
      renderPdfList();
    } else {
      const pdfs = paths.filter(isPdfPath);
      if (!pdfs.length) { toast("Drop PDF files (.pdf)"); return; }
      const list = pdfMode === "split" ? [pdfs[0]] : pdfs;
      if (pdfMode === "split") pdfItems = [];
      for (const p of list) {
        try {
          const info = await invoke("get_pdf_info", { path: p });
          pdfItems.push({ path: p, name: info.filename, pages: info.pages, size: info.size });
        } catch (e) {
          toast("Invalid PDF: " + e);
        }
      }
      if (pdfMode === "split" && pdfItems[0] && !$("pdfSplitSpec").value.trim()) {
        $("pdfSplitSpec").value = pdfItems[0].pages > 1 ? `1-${Math.ceil(pdfItems[0].pages / 2)}` : "1";
      }
      renderPdfList();
    }
  }

  const pickPdf = async () => {
    const isImg = pdfMode === "img2pdf";
    const list = await invoke("pick_files", {
      title: isImg ? "Select Images for PDF" : "Select PDF File(s)",
      multi: pdfMode !== "split",
      filterKind: isImg ? "image" : "pdf",
    });
    if (list.length) await addPdfPaths(list);
  };
  $("btnPdfAdd").onclick = pickPdf;
  $("pdfEmpty").onclick = pickPdf;
  $("btnPdfClear").onclick = () => { pdfItems = []; renderPdfList(); };
  $("sPdfMargin").oninput = () => $("vPdfMargin").textContent = $("sPdfMargin").value + " pt";
  $("pdfList").addEventListener("click", (e) => {
    const up = e.target.closest("[data-pup]");
    if (up) { const i = Number(up.dataset.pup); [pdfItems[i - 1], pdfItems[i]] = [pdfItems[i], pdfItems[i - 1]]; renderPdfList(); return; }
    const dn = e.target.closest("[data-pdn]");
    if (dn) { const i = Number(dn.dataset.pdn); [pdfItems[i + 1], pdfItems[i]] = [pdfItems[i], pdfItems[i + 1]]; renderPdfList(); return; }
    const del = e.target.closest("[data-pdel]");
    if (del) { pdfItems.splice(Number(del.dataset.pdel), 1); renderPdfList(); }
  });
  $("pdfSplitQuick").addEventListener("click", (e) => {
    const b = e.target.closest("[data-psq]");
    if (!b || !pdfItems[0]) return;
    const n = pdfItems[0].pages || 1;
    const mid = Math.max(1, Math.floor(n / 2));
    const kind = b.dataset.psq;
    if (kind === "first") $("pdfSplitSpec").value = mid > 1 ? `1-${mid}` : "1";
    else if (kind === "second") $("pdfSplitSpec").value = mid < n ? `${mid + 1}-${n}` : `${n}`;
    else if (kind === "odd") $("pdfSplitSpec").value = Array.from({ length: n }, (_, i) => i + 1).filter((x) => x % 2 === 1).join(", ");
    else if (kind === "even") $("pdfSplitSpec").value = Array.from({ length: n }, (_, i) => i + 1).filter((x) => x % 2 === 0).join(", ") || "1";
  });

  $("btnPdfRun").onclick = async () => {
    $("btnPdfRun").disabled = true;
    setJob(true, 30, "Processing PDF...", false);
    try {
      let res;
      if (pdfMode === "img2pdf") {
        res = await invoke("run_images_to_pdf", {
          req: {
            image_paths: pdfItems.map((x) => x.path),
            page_size: $("pdfPageSize").value,
            margin: parseFloat($("sPdfMargin").value) || 0,
          },
        });
      } else if (pdfMode === "merge") {
        res = await invoke("run_merge_pdfs", {
          req: { pdf_paths: pdfItems.map((x) => x.path) },
        });
      } else {
        res = await invoke("run_split_pdf", {
          req: { pdf_path: pdfItems[0].path, page_spec: $("pdfSplitSpec").value },
        });
      }
      showResult(res);
      toast(res.message);
    } catch (e) {
      toast("PDF error: " + e);
    } finally {
      setJob(false);
      renderPdfList();
    }
  };

  // ==================== GLOBAL DRAG & DROP + KEYBOARD + CLIPBOARD PASTE ====================
  listen("native-drag-hover", (ev) => $("dropVeil").classList.toggle("show", Boolean(ev.payload)));
  listen("native-drop-paths", (ev) => {
    const paths = Array.isArray(ev.payload) ? ev.payload : [];
    if (!paths.length) return;
    if (activeTool === "trim") loadTrimVideo(paths[0]);
    else if (activeTool === "gif") {
      if (paths.length === 1 && isGifPath(paths[0])) loadGifVideo(paths[0]);
      else if (paths.length > 1 || isStaticImagePath(paths[0])) { setGifMode("images"); gifImgs.push(...paths.filter(isImagePath)); renderGifImgStrip(); }
      else loadGifVideo(paths[0]);
    } else if (activeTool === "discord") loadDiscordVideo(paths[0]);
    else if (activeTool === "audio") loadAudioFile(paths[0]);
    else if (activeTool === "merge") {
      if (mergeMode === "join") { mergeClips.push(...paths); renderMergeList(); }
      else {
        for (const p of paths) {
          if (/\.(mp3|wav|flac|ogg|m4a|aac|opus|wma)$/i.test(p)) { muxAudPath = p; $("muxAudName").textContent = fileNameOf(p); }
          else { muxVidPath = p; $("muxVidName").textContent = fileNameOf(p); }
        }
        updateMergeReady();
      }
    }
    else if (activeTool === "photo") { if (isImagePath(paths[0])) loadPhotoPath(paths[0]); else toast("Drop an image file"); }
    else if (activeTool === "collage") addCollagePaths(paths);
    else if (activeTool === "convert") addConvPaths(paths);
    else if (activeTool === "pdf") addPdfPaths(paths);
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
    if (activeTool === "photo" && phFloatText) {
      if (e.key === "Enter" && document.activeElement?.tagName.toLowerCase() !== "textarea") {
        e.preventDefault();
        stampFloatingText();
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        cancelFloatingText();
        return;
      }
    }
    const tag = (document.activeElement?.tagName || "").toLowerCase();
    if (tag === "input" || tag === "textarea" || tag === "select") return;
    if (activeTool === "trim" && trimPath) {
      if (e.code === "Space") { e.preventDefault(); $("btnTrimPlay").click(); }
      else if (e.key === "i" || e.key === "I") $("btnTrimSetIn").click();
      else if (e.key === "o" || e.key === "O") $("btnTrimSetOut").click();
      else if (e.key === "ArrowLeft") $("btnTrimPrevF").click();
      else if (e.key === "ArrowRight") $("btnTrimNextF").click();
    } else if (activeTool === "gif" && gifMode === "video" && gifVidPath) {
      if (e.code === "Space") { e.preventDefault(); $("btnGifPlay").click(); }
      else if (e.key === "i" || e.key === "I") $("btnGifSetIn").click();
      else if (e.key === "o" || e.key === "O") $("btnGifSetOut").click();
      else if (e.key === "ArrowLeft") $("btnGifPrevF").click();
      else if (e.key === "ArrowRight") $("btnGifNextF").click();
    } else if (activeTool === "photo") {
      if (e.code === "Space" && !phSpaceHeld) { e.preventDefault(); phSpaceHeld = true; updatePhotoCursor(); }
      else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z") { e.preventDefault(); $("btnPhUndo").click(); }
      else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "y") { e.preventDefault(); $("btnPhRedo").click(); }
    }
  });

  refreshConfig();
})();
