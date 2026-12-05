const copyButton = document.querySelector("[data-copy]");

if (copyButton && navigator.clipboard?.writeText) {
  const commands = document.getElementById(copyButton.dataset.copy);
  const status = document.querySelector(".copy-status");

  copyButton.hidden = false;
  copyButton.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(commands.textContent);
      status.textContent = "Commands copied.";
    } catch {
      status.textContent = "Select the commands to copy them.";
    }
  });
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
