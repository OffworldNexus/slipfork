/*
 * asciinema-init.js: mounts every recording marked `.asciinema-cast[data-asciinema-src]`.
 *
 * Player: asciinema-player 3.19.0 (Apache-2.0), vendored as asciinema-player.min.js; the licence
 * is in asciinema-player.LICENSE. Nothing here touches the network: the cast is a same-origin file.
 *
 * Zensical's instant navigation swaps page content without a reload, so the observer mounts
 * recordings that arrive after the first load. Each element is marked before the player is
 * created, so it is never mounted twice.
 */
(function () {
  "use strict";

  var SELECTOR = ".asciinema-cast[data-asciinema-src]";
  var MOUNTED = "asciinemaMounted";

  function downloadLink(el, src) {
    if (el.querySelector("a")) return;
    var p = document.createElement("p");
    var a = document.createElement("a");
    a.href = src;
    a.textContent = "Download the recording (asciicast v2)";
    p.appendChild(a);
    el.appendChild(p);
  }

  function mount(el) {
    if (el.dataset[MOUNTED] === "1") return;
    var src = new URL(el.getAttribute("data-asciinema-src"), document.baseURI).href;
    if (!window.AsciinemaPlayer) {
      downloadLink(el, src);
      return;
    }
    el.dataset[MOUNTED] = "1";
    var cols = parseInt(el.getAttribute("data-cols"), 10);
    var rows = parseInt(el.getAttribute("data-rows"), 10);
    var options = {
      idleTimeLimit: 1.5,
      fit: "width",
      preload: true,
      theme: "auto",
    };
    if (cols > 0) options.cols = cols;
    if (rows > 0) options.rows = rows;
    try {
      window.AsciinemaPlayer.create(src, el, options);
    } catch (err) {
      el.dataset[MOUNTED] = "0";
      downloadLink(el, src);
      console.error("asciinema-init: could not mount " + src, err);
    }
  }

  function scan() {
    var nodes = document.querySelectorAll(SELECTOR);
    for (var i = 0; i < nodes.length; i++) mount(nodes[i]);
  }

  // Coalesce bursts of DOM mutations into one scan. A timer, not requestAnimationFrame:
  // frames are not guaranteed while a tab is hidden or headless.
  var pending = false;
  function scheduleScan() {
    if (pending) return;
    pending = true;
    window.setTimeout(function () {
      pending = false;
      scan();
    }, 0);
  }

  function start() {
    scan();
    if (!window.MutationObserver) return;
    new MutationObserver(scheduleScan).observe(document.body, {
      childList: true,
      subtree: true,
    });
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", start);
  } else {
    start();
  }
})();
