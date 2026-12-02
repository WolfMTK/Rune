document.addEventListener("DOMContentLoaded", () => {
    const themeToggle = document.querySelector(".theme-toggle");

    if (!themeToggle) return;

    const github = document.createElement("a");

    github.href = "https://github.com/WolfMTK/Rune";
    github.target = "_blank";
    github.rel = "noopener noreferrer";
    github.className = "github-button";
    github.title = "GitHub";
    github.setAttribute("aria-label", "Rune GitHub repository");

    github.innerHTML = '<i class="fa-brands fa-github"></i>';

    themeToggle.parentElement.insertBefore(
        github,
        themeToggle.nextSibling
    );
});
