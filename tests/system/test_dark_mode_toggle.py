import pathlib
import re


def test_dark_mode_toggle_button_exists():
    """base.html にダークモード切替ボタンが存在すること。"""
    templates_dir = pathlib.Path(__file__).resolve().parents[2] / "templates"
    base_html = templates_dir / "base.html"
    content = base_html.read_text(encoding="utf-8")
    assert 'id="dark-mode-toggle"' in content, (
        "dark-mode-toggle ボタンが base.html に存在しません"
    )
    assert "🌙" in content, "ダークモード切替アイコン（🌙）が base.html に存在しません"


def test_dark_mode_js_has_csp_nonce():
    """base.html のダークモード用インライン script に CSP nonce が付与されていること。"""
    templates_dir = pathlib.Path(__file__).resolve().parents[2] / "templates"
    base_html = templates_dir / "base.html"
    content = base_html.read_text(encoding="utf-8")
    script_tag_re = re.compile(r"<script\b([^>]*)>", re.IGNORECASE)
    found_dark_mode_script = False
    found_nonce = False
    for match in script_tag_re.finditer(content):
        attrs = match.group(1)
        if re.search(r"\bsrc\s*=", attrs, re.IGNORECASE):
            continue
        # inline script の中身を取得（開始タグから次の </script> まで）
        start = match.end()
        end = content.find("</script>", start)
        if end == -1:
            continue
        script_body = content[start:end]
        if "dark-mode-body" in script_body or "dark-mode-toggle" in script_body:
            found_dark_mode_script = True
            if "request.state.csp_nonce" in attrs:
                found_nonce = True
    assert found_dark_mode_script, (
        "ダークモード用インライン script が base.html に存在しません"
    )
    assert found_nonce, (
        "ダークモード用インライン script に CSP nonce が付与されていません"
    )
