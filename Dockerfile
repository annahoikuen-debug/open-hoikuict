FROM rust:1.83-slim AS rust-builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends python3 python3-pip python3-venv \
    && rm -rf /var/lib/apt/lists/* \
    && pip3 install --no-cache-dir --break-system-packages maturin

WORKDIR /build
COPY rust/ ./rust/
RUN maturin build --release --manifest-path rust/hoikuict_core/Cargo.toml -o /wheels \
    && maturin build --release --manifest-path rust/nushift_core/Cargo.toml -o /wheels

FROM python:3.12-slim

ENV PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1 \
    TZ=Asia/Tokyo \
    HOIKUICT_DATABASE_URL=sqlite:////data/hoikuict.db \
    HOIKU_FACILITY_BUNREI_DB_PATH=/data/facility.sqlite

WORKDIR /app

COPY requirements.txt ./
COPY --from=rust-builder /wheels /tmp/wheels
RUN apt-get update \
    && apt-get install -y --no-install-recommends coinor-cbc \
    && rm -rf /var/lib/apt/lists/* \
    && pip install --no-cache-dir -r requirements.txt /tmp/wheels/*.whl \
    && rm -rf /tmp/wheels \
    && useradd --create-home --shell /usr/sbin/nologin appuser \
    && mkdir -p /data /backup /app/storage \
    && chown -R appuser:appuser /data /backup /app/storage

COPY . .
RUN chown -R appuser:appuser /app

USER appuser

EXPOSE 8000

CMD ["uvicorn", "main:app", "--host", "0.0.0.0", "--port", "8000", "--proxy-headers"]
