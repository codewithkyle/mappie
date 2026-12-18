"use strict";

/*
 * <image-compare value="49" before="Other tools" after="Mappie" label="…" badges>
 *   <img …>  the before picture
 *   <img …>  the after picture, revealed right of the split, or a <video>
 * </image-compare>
 *
 * Adds the divider and an invisible range input over the whole picture, so
 * dragging, clicking and the arrow keys all move the split. `badges` also
 * labels each side with its name. A video holds still for readers who ask
 * for less motion.
 */
class ImageCompare extends HTMLElement {
  connectedCallback() {
    if (this.slider) return;
    const before = this.getAttribute("before") || "Before";
    const after = this.getAttribute("after") || "After";

    if (this.hasAttribute("badges")) {
      for (const name of [before, after]) {
        const badge = document.createElement("b");
        badge.className = "badge";
        badge.ariaHidden = "true";
        badge.textContent = name;
        this.append(badge);
      }
    }

    const line = document.createElement("div");
    line.className = "line";
    line.ariaHidden = "true";
    line.innerHTML = "<span>◀ ▶</span>";

    const slider = document.createElement("input");
    slider.type = "range";
    slider.value = this.getAttribute("value") || "50";
    slider.setAttribute("aria-label", this.getAttribute("label") || `Compare ${before} and ${after}`);
    const update = () => {
      const value = Number(slider.value);
      this.style.setProperty("--split", value + "%");
      slider.setAttribute("aria-valuetext", `${value}% ${before}, ${100 - value}% ${after}`);
    };
    slider.addEventListener("input", update);
    this.append(line, slider);
    this.slider = slider;

    const video = this.querySelector("video");
    if (video && matchMedia("(prefers-reduced-motion: reduce)").matches) {
      video.autoplay = false;
      video.pause();
    }
    update();
  }
}
customElements.define("image-compare", ImageCompare);

/*
 * The pictures beside the text drift a little as they scroll by.
 */
{
  const art = [...document.querySelectorAll(".art")];
  const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
  let frame = 0;

  function paint() {
    frame = 0;
    const h = innerHeight;
    for (const el of art) {
      if (reducedMotion.matches) { el.style.removeProperty("--rise"); continue; }
      const box = el.parentElement.getBoundingClientRect();
      const t = Math.max(-1, Math.min(1, (box.top + box.height / 2 - h * 0.5) / h));
      el.style.setProperty("--rise", t * 28 + "px");
    }
  }

  addEventListener("scroll", () => { if (!frame) frame = requestAnimationFrame(paint); }, { passive: true });
  addEventListener("resize", paint);
  reducedMotion.addEventListener("change", paint);
  paint();
}
