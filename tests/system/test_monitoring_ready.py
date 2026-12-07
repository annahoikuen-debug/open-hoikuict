from fastapi import FastAPI
from fastapi.testclient import TestClient

from routers.monitoring import router as monitoring_router


def test_health_ready_includes_solver_check():
    app = FastAPI()
    app.include_router(monitoring_router)
    client = TestClient(app)

    res = client.get("/health/ready")
    body = res.json()
    assert "checks" in body
    assert "solver" in body["checks"]
    assert body["checks"]["solver"] in ("ok", "unavailable")
