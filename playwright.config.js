// playwright.config.js
module.exports = {
  // Pin discovery to the specs' actual home; the previous repo-root testDir
  // made bare `npx playwright test` crawl target/, node_modules/ and any
  // stray *.spec.js in the tree.
  testDir: "tools",
  use: { headless: true, viewport: { width: 1440, height: 1000 } },
  reporter: [["list"], ["html", { open: "never" }]],
};
