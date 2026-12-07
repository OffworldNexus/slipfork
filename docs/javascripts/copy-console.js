/*
 * Copy a `console` block as the commands you would type.
 *
 * Why: the theme's copy button reads the block's whole text, so a pasted line
 * starts with `$ ` and drags the command's output along. Pygments already marks
 * both: `.gp` is a prompt (`$ `, `> ` on a `\` continuation) and `.go` is output.
 * This script copies the block minus those, and nothing else changes: a `text`,
 * `forkfile` or `python` block copies exactly as rendered.
 *
 * How: one classic script, no modules, no network. It does not replace the
 * button. On a click it works out the commands and holds them for the `copy`
 * event the theme's own copy raises a moment later, then swaps the clipboard
 * text there. The theme keeps its "Copied to clipboard" feedback, and where
 * anything is missing (no `clipboardData`, a block with no command prompt, an
 * empty result) the stock copy goes through untouched.
 *
 * Both listeners sit on `document`, so a page `navigation.instant` swaps in
 * needs nothing re-bound.
 *
 * `extract` is a pure function of the block's segments and is the test surface
 * (`globalThis.ConsoleCopy`); the rest touches the document.
 */
(function (global) {
  "use strict";

  if (global.ConsoleCopy) {
    return;
  }

  // A segment is `{ kind: "text" | "prompt" | "output", text }`, in document
  // order. Returns the text to copy, or null when the block should copy stock:
  // no command prompt in it (an output-only block), or nothing left after
  // stripping.
  function extract(segments) {
    var lines = [[]];
    var hasCommand = false;
    for (var i = 0; i < segments.length; i++) {
      var segment = segments[i];
      if (segment.kind === "prompt" && segment.text.charAt(0) !== "#") {
        hasCommand = true;
      }
      var parts = segment.text.split("\n");
      for (var p = 0; p < parts.length; p++) {
        if (p > 0) {
          lines.push([]);
        }
        if (parts[p] !== "") {
          lines[lines.length - 1].push({ kind: segment.kind, text: parts[p] });
        }
      }
    }
    if (!hasCommand) {
      return null;
    }

    var kept = [];
    for (var l = 0; l < lines.length; l++) {
      var text = "";
      var output = false;
      var stripped = false;
      for (var s = 0; s < lines[l].length; s++) {
        var piece = lines[l][s];
        if (piece.kind === "output") {
          output = true;
        } else if (piece.kind === "prompt" && piece.text.charAt(0) !== "#") {
          // `$ ` and `> ` go. A `# ` "prompt" is how Pygments reads a comment
          // line, so it stays: dropping it would leave bare words to paste.
          stripped = true;
        } else {
          text += piece.text;
        }
      }
      if ((output || stripped) && text.trim() === "") {
        continue;
      }
      kept.push(text);
    }

    var result = [];
    for (var k = 0; k < kept.length; k++) {
      var blank = kept[k].trim() === "";
      if (blank && (result.length === 0 || result[result.length - 1] === "")) {
        continue;
      }
      result.push(blank ? "" : kept[k]);
    }
    while (result.length && result[result.length - 1] === "") {
      result.pop();
    }
    return result.length ? result.join("\n") : null;
  }

  // The kind of one text node: the nearest `.gp` / `.go` / `.gt` ancestor
  // inside the block decides. `.gt` is a Pygments traceback line, output too.
  function kindOf(node, code) {
    for (var el = node.parentNode; el && el !== code; el = el.parentNode) {
      var list = el.classList;
      if (list && list.contains("gp")) {
        return "prompt";
      }
      if (list && (list.contains("go") || list.contains("gt"))) {
        return "output";
      }
    }
    return "text";
  }

  function segmentsOf(code) {
    var walker = document.createTreeWalker(code, NodeFilter.SHOW_TEXT);
    var segments = [];
    for (var node = walker.nextNode(); node; node = walker.nextNode()) {
      segments.push({ kind: kindOf(node, code), text: node.nodeValue || "" });
    }
    return segments;
  }

  // The commands to copy for the theme's copy button `button`, or null to
  // leave the stock copy alone (not a `console` block, or nothing to strip).
  function commandsFor(button) {
    var selector = button.getAttribute("data-clipboard-target");
    var code = selector ? document.querySelector(selector) : null;
    if (!code || !code.closest(".language-console")) {
      return null;
    }
    return extract(segmentsOf(code));
  }

  var pending = null;

  function onClick(event) {
    pending = null;
    var target = event.target;
    var button = target && target.closest
      ? target.closest("[data-md-type=copy]")
      : null;
    if (!button) {
      return;
    }
    pending = commandsFor(button);
    // The theme copies synchronously inside this same click; whatever it did
    // not claim is dropped so a later, unrelated copy is never rewritten.
    setTimeout(function () {
      pending = null;
    }, 0);
  }

  function onCopy(event) {
    if (pending === null || !event.clipboardData) {
      return;
    }
    event.clipboardData.setData("text/plain", pending);
    event.preventDefault();
    pending = null;
  }

  global.ConsoleCopy = { extract: extract };

  if (typeof document !== "undefined" && document.addEventListener) {
    document.addEventListener("click", onClick, true);
    document.addEventListener("copy", onCopy, true);
  }
})(typeof globalThis !== "undefined" ? globalThis : this);
