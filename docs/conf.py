from datetime import datetime

current_year = datetime.now().year

project = "Rune"
copyright = f"{current_year}, Rune"
author = "Alexander Kuzmin"

html_title = "Rune"
html_theme = "furo"
exclude_patterns = ["README.md"]
html_static_path = ["_static"]
html_css_files = [
    "base.css",

    # url
    "https://cdnjs.cloudflare.com/ajax/libs/font-awesome/6.7.2/css/all.min.css",
]
html_js_files = ["github-button.js"]

html_theme_options = {
    "sidebar_hide_name": False,
    "light_logo": "logo.svg",
    "dark_logo": "logo.svg",
    "light_css_variables": {
        "color-brand-primary": "black",
        "color-brand-content": "#024bb0",
        "color-link": "#024bb0",
        "color-link--hover": "#024bb0",
    },
    "dark_css_variables": {
        "color-brand-primary": "#ffffff",
        "color-brand-content": "#5192d2",
        "color-link": "#5192d2",
        "color-link--hover": "#5192d2",
    },
}

extensions = [
    "sphinx.ext.autodoc",
    "sphinx.ext.napoleon",
    "sphinx.ext.extlinks",
    "sphinx.ext.intersphinx",
    "sphinx_copybutton",
    "sphinx_design",
    "IPython.sphinxext.ipython_console_highlighting",
    "myst_parser",
]

intersphinx_mapping = {
    "python": ("https://docs.python.org/3", None),
}

autodoc_typehints = "none"
napoleon_numpy_docstring = True
napoleon_google_docstring = False
napoleon_use_rtype = False
default_role = "obj"

copybutton_prompt_text = r">>> |\.\.\. |\$ |In \[\d*\]: | {2,5}\.\.\.: "
copybutton_prompt_is_regexp = True
