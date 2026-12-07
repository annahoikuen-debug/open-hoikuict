import pytest

import security_config


def test_production_without_secret_key_raises_runtime_error(monkeypatch):
    monkeypatch.setenv("HOIKUICT_ENV", "production")
    monkeypatch.delenv("HOIKUICT_SECRET_KEY", raising=False)
    monkeypatch.delenv("SECRET_KEY", raising=False)

    with pytest.raises(RuntimeError):
        security_config.validate_runtime_security()
