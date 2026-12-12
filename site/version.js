/*
 * ZirvOS website — SINGLE SOURCE OF TRUTH for the release version.
 *
 * To ship a new version, edit ONLY this file (and nothing else on the site).
 * Every page loads this file; any `{{TOKEN}}` written in HTML text, attributes
 * (alt, content, title, data-*) or JS strings is replaced at load time.
 *
 *   {{VER}}     -> "v1.0"            short version
 *   {{STAGE}}   -> "Beta"            release stage (shown in the orange badge; set "" for GA)
 *   {{FULL}}    -> "v1.0 Beta"       version + stage
 *   {{TAG}}     -> "v1.0-beta"       git tag / release tag
 *   {{KERNEL}}  -> "v1.0-beta"       kernel version string
 *   {{ISO}}     -> "zirvos-v1.0-beta.iso"
 *   {{LEGACY}}  -> "v0.7.x – v0.8.x" older, maintenance-only lines
 *
 * Works on GitHub Pages: plain static JS, no build step required.
 */
(function () {
  "use strict";

  var V = {
    ver: "v1.0",
    stage: "Beta",
    tag: "v1.0-beta",
    kernel: "v1.0-beta",
    legacy: "v0.7.x \u2013 v0.8.x",
  };
  V.full = V.stage ? V.ver + " " + V.stage : V.ver;
  V.iso = "zirvos-" + V.tag + ".iso";

  var MAP = {
    VER: V.ver,
    STAGE: V.stage,
    FULL: V.full,
    TAG: V.tag,
    KERNEL: V.kernel,
    ISO: V.iso,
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
      var attrs = els[i].attributes;
      for (var j = 0; j < attrs.length; j++) {
        var a = attrs[j];
        if (a.value.indexOf("{{") !== -1) a.value = fill(a.value);
      }
      // Hide empty stage badges (e.g. when STAGE is "" for a GA release)
      if (els[i].classList && els[i].classList.contains("beta-badge") && !els[i].textContent.trim()) {
        els[i].style.display = "none";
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
