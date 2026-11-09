// Every pop-up menu and pop-up panel goes on screen through here. The page's panels, the sample
// editor and the dialogs each have their own z-index, so a pop-up with a z-index of its own
// sits above some of them and below others. A pop-up in the browser's top layer is above all
// of them, whatever their z-index, so it is always on top and gets the clicks first.

/** Add `el` to the page in the top layer. Call it before measuring the pop-up. */
export function showOnTop(el: HTMLElement): void {
  el.setAttribute("popover", "manual");
  document.body.append(el);
  if (typeof el.showPopover === "function") el.showPopover();
}
