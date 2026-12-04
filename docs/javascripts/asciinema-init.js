/*
 * asciinema-init.js: mounts every recording marked `.asciinema-cast[data-asciinema-src]`.
 *
 * Player: asciinema-player 3.19.0 (Apache-2.0), vendored as asciinema-player.min.js; the licence
 * is in asciinema-player.LICENSE. Nothing here touches the network: the cast is a same-origin file.
 *
 * Each recording autoplays once, when at least half of it scrolls into view, and keeps its
 * controls. Zensical's instant navigation swaps page content without a reload, so the observer
 * mounts recordings that arrive after the first load. Each element is marked before the player is
 * created, so it is never mounted twice, and its player is kept on the element as
 * `el.asciinemaPlayer` (no global state). The autoplay observer is kept on the element as
 * `el.asciinemaObserver` and disconnected once it fires or once its element leaves the page.
 */
(function () {
  "use strict";

  var SELECTOR = ".asciinema-cast[data-asciinema-src]";
  var MOUNTED = "asciinemaMounted";
  // Elements whose autoplay observer is still armed.
  var watching = [];

  function downloadLink(el, src) {
    if (el.querySelector("a")) return;
    var p = document.createElement("p");
    var a = document.createElement("a");
    a.href = src;
    a.textContent = "Download the recording (asciicast v2)";
    p.appendChild(a);
    el.appendChild(p);
  }

  function stopWatching(el) {
    if (!el.asciinemaObserver) return;
    el.asciinemaObserver.disconnect();
    el.asciinemaObserver = null;
  }

  // Release the observer of every element that instant navigation has removed from the page, and
  // of every element whose autoplay has already fired.
  function releaseDetached() {
    watching = watching.filter(function (el) {
      if (el.isConnected && el.asciinemaObserver) return true;
      stopWatching(el);
      return false;
    });
  }

  // Play once, the first time half of the recording is on screen. The observer then stops, so a
  // recording never restarts when the reader scrolls back up. If the observer cannot be made, the
  // player is still mounted with its controls; it just does not autoplay.
  function autoplayOnView(el, player) {
    if (!("IntersectionObserver" in window)) return;
    var observer;
    try {
      observer = new IntersectionObserver(
        function (entries) {
          for (var i = 0; i < entries.length; i++) {
            if (entries[i].isIntersecting && entries[i].intersectionRatio >= 0.5) {
              stopWatching(el);
              var started = player.play();
              if (started && started.catch) started.catch(function () {});
              return;
            }
          }
        },
        { threshold: [0.5] }
      );
    } catch (err) {
      console.error("asciinema-init: autoplay unavailable", err);
      return;
    }
    el.asciinemaObserver = observer;
    watching.push(el);
    observer.observe(el);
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
    // fit "none": the player does not scale itself to its box. The size is the CSS pin in
    // asciinema-cast.css (one sizing rule); scaling to the box would shrink 100 columns on a phone.
    var options = {
      idleTimeLimit: 1,
      fit: "none",
      preload: true,
      speed: 1.5,
      theme: "asciinema",
    };
    if (cols > 0) options.cols = cols;
    if (rows > 0) options.rows = rows;
    var player;
    try {
      player = window.AsciinemaPlayer.create(src, el, options);
    } catch (err) {
      el.dataset[MOUNTED] = "0";
      downloadLink(el, src);
      console.error("asciinema-init: could not mount " + src, err);
      return;
    }
    el.asciinemaPlayer = player;
    autoplayOnView(el, player);
  }

  function scan() {
    releaseDetached();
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
