import pathlib
import re


def test_all_inline_scripts_have_csp_nonce():
    templates_dir = pathlib.Path(__file__).resolve().parents[2] / "templates"
    script_tag_re = re.compile(r"<script\b([^>]*)>", re.IGNORECASE)
    missing: list[str] = []

    for html_file in sorted(templates_dir.rglob("*.html")):
        content = html_file.read_text(encoding="utf-8")
        for match in script_tag_re.finditer(content):
            attrs = match.group(1)
            if re.search(r"\bsrc\s*=", attrs, re.IGNORECASE):
                continue
            if "request.state.csp_nonce" not in attrs:
                rel = html_file.relative_to(templates_dir)
                missing.append(f"{rel}: <script{attrs}>")

    assert not missing, "Inline <script> missing CSP nonce:\n" + "\n".join(missing)
