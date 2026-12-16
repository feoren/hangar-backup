// Before the page is drawn, so it does not flash in the other colors. A file of its own because
// the server's content security policy runs no script inside the page.
try {
  if (localStorage.getItem("hangar-backup-theme") === "light") {
    document.documentElement.dataset.theme = "light";
    document.querySelector('meta[name="theme-color"]')?.setAttribute("content", "#ffffff");
  }
} catch {
  // Without storage it is dark.
}
