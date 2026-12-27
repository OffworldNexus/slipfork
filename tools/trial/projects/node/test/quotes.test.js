const test = require("node:test");
const assert = require("node:assert");
const { QUOTES } = require("../lib/quotes");

test("there are quotes", () => {
  assert.ok(QUOTES.length > 0);
});
