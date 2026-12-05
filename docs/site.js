if (navigator.clipboard?.writeText) {
  for (const button of document.querySelectorAll("[data-copy]")) {
    const commands = document.getElementById(button.dataset.copy);
    const status = document.getElementById(button.dataset.copy + "-status");

    button.hidden = false;
    button.addEventListener("click", async () => {
      try {
        await navigator.clipboard.writeText(commands.textContent);
        status.textContent = "Commands copied.";
      } catch {
        status.textContent = "Select the commands to copy them.";
      }
    });
  }
}

const viewer = document.getElementById("image-viewer");

if (viewer?.showModal) {
  const image = document.getElementById("viewer-image");
  const original = document.getElementById("viewer-original");
  const caption = document.getElementById("viewer-caption");
  let opener;

  for (const link of document.querySelectorAll("[data-shot]")) {
    link.addEventListener("click", (event) => {
      if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      event.preventDefault();
      opener = link;
      image.alt = link.querySelector("img").alt;
      image.src = link.href;
      original.href = link.href;
      caption.textContent = link.closest("figure").querySelector("figcaption").textContent.trim();
      viewer.showModal();
    });
  }

  viewer.addEventListener("close", () => opener?.focus({ preventScroll: true }));
}
