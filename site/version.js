/*
 * ============================================================================
 * ZirvOS Website — SINGLE-FILE GLOBAL VERSION CONFIG (GitHub Pages Compatible)
 * ============================================================================
 * Edit ONLY the values in `ZIRVOS_SITE_CONFIG` below to bump the version
 * across EVERY HTML page, JavaScript view, QEMU command, metadata tag, and
 * rendered documentation manual on the ZirvOS website.
 *
 * Supported tokens (usable in any HTML text, attribute, doc, or JS string):
 *   {{VER}}    -> short version       (e.g. "v1.0")
 *   {{STAGE}}  -> orange badge label  (e.g. "Beta", or "" for final stable GA)
 *   {{FULL}}   -> version + stage     (e.g. "v1.0 Beta")
 *   {{TAG}}    -> Git / Release tag   (e.g. "v1.0-beta")
 *   {{KERNEL}} -> kernel version tag  (e.g. "v1.0-beta")
 *   {{ISO}}    -> bootable ISO name   (e.g. "zirvos-v1.0-beta.iso")
 *   {{IMG}}    -> UEFI disk img name  (e.g. "zirvos-v1.0-beta-uefi.img")
 *   {{LEGACY}} -> previous line range (e.g. "v0.7.x – v0.9.x")
 *
 * Also supports declarative elements: <span data-ver="full"></span>
 * Pure static JS — zero build step, works directly on GitHub Pages & offline.
 */
(function () {
  "use strict";

  var ZIRVOS_SITE_CONFIG = {
    ver: "v1.0",
    stage: "Beta",
    tag: "v1.0-beta",
    kernel: "v1.0-beta",
    legacy: "v0.7.x \u2013 v0.9.x",
  };

  var V = {
    ver: ZIRVOS_SITE_CONFIG.ver,
    stage: ZIRVOS_SITE_CONFIG.stage,
    tag: ZIRVOS_SITE_CONFIG.tag,
    kernel: ZIRVOS_SITE_CONFIG.kernel,
    legacy: ZIRVOS_SITE_CONFIG.legacy,
  };
  V.full = V.stage ? V.ver + " " + V.stage : V.ver;
  V.iso = "zirvos-" + V.tag + ".iso";
  V.img = "zirvos-" + V.tag + "-uefi.img";

  var MAP = {
    VER: V.ver,
    STAGE: V.stage,
    FULL: V.full,
    TAG: V.tag,
    KERNEL: V.kernel,
    ISO: V.iso,
    IMG: V.img,
    LEGACY: V.legacy,
  };

  function fill(s) {
    if (typeof s !== "string" || s.indexOf("{{") === -1) return s;
    return s.replace(/\{\{([A-Z]+)\}\}/g, function (m, k) {
      return Object.prototype.hasOwnProperty.call(MAP, k) ? MAP[k] : m;
    });
  }

  function applyTo(root) {
    if (!root) return;
    var walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, null);
    var n;
    while ((n = walker.nextNode())) {
      if (n.nodeValue.indexOf("{{") !== -1) n.nodeValue = fill(n.nodeValue);
    }
    var els = root.querySelectorAll ? root.querySelectorAll("*") : [];
    for (var i = 0; i < els.length; i++) {
      var el = els[i];
      var attrs = el.attributes;
      for (var j = 0; j < attrs.length; j++) {
        var a = attrs[j];
        if (a.value.indexOf("{{") !== -1) a.value = fill(a.value);
      }
      var dv = el.getAttribute && el.getAttribute("data-ver");
      if (dv && Object.prototype.hasOwnProperty.call(V, dv)) {
        el.textContent = V[dv];
      }
      if (el.classList && el.classList.contains("beta-badge") && !el.textContent.trim()) {
        el.style.display = "none";
      }
    }
  }

  V.fill = fill;
  V.apply = function (root) {
    applyTo(root || document.body);
    if (!root) {
      document.title = fill(document.title);
      document.querySelectorAll("meta[content]").forEach(function (m) {
        m.setAttribute("content", fill(m.getAttribute("content")));
      });
    }
  };

  window.ZIRVOS_VERSION = V;
  V.apply();
})();
