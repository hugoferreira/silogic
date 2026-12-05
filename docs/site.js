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
