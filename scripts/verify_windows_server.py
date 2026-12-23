"""Opt-in Windows integration with fictional data and loopback-only listeners.

Default: no services or machine settings are changed. --service explicitly adds
a temporary service with a dedicated virtual account and removes it afterward.
Neither mode changes firewall/DNS/power/trust settings or sends mail.
"""

from __future__ import annotations

import argparse
import atexit
import json
import re
import secrets
import shutil
import socket
import ssl
import subprocess
import sys
import time
from http.cookiejar import CookieJar
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import (
    HTTPCookieProcessor,
    HTTPSHandler,
    ProxyHandler,
    Request,
    build_opener,
)

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from beta_setup.core import clean_environment, make_config
from scripts.build_beta_bundle import selected
from windows_setup import platform
from windows_setup.configuration import (
    caddy_config,
    ports,
    production_environment,
    service_xml,
)
from windows_setup.migration import migrate
from windows_setup.operations import control, wait_healthy
from windows_setup.storage import atomic_json, save_secrets


def cleanup_service_instance(code, data, identifier, workspace):
    from beta_setup.core import reject_links

    expected = platform.instance_paths(identifier)
    if (code, data) != expected or code.name != identifier or data.name != identifier:
        raise AssertionError("Refusing cleanup outside verified instance paths")
    if platform.service_state(identifier)["exists"]:
        platform.change_service(code, identifier, "stop")
        platform.change_service(code, identifier, "uninstall")
    if (data / "logs").is_dir():
        shutil.copytree(data / "logs", workspace / "service-logs", dirs_exist_ok=True)
    for folder in (code, data):
        if not folder.exists():
            continue
        reject_links(folder)
        for item in folder.rglob("*"):
            reject_links(item)
        shutil.rmtree(folder)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--workspace", type=Path, required=True)
    parser.add_argument("--components", type=Path, required=True)
    parser.add_argument(
        "--service",
        action="store_true",
        help="Opt-in temporary SCM service; requires administrator",
    )
    parser.add_argument("--bundle", type=Path)
    args = parser.parse_args()
    if args.service and (not platform.is_admin() or not args.bundle):
        raise SystemExit(
            "Service verification requires administrator and a verified --bundle."
        )
    identifier = secrets.token_hex(16)
    workspace = args.workspace.resolve() / identifier[:8]
    workspace.mkdir(parents=True, exist_ok=False)
    code = workspace / "code"
    app = code / "app"
    source = workspace / "trial"
    trial = source / "app"
    data = workspace / "data"
    if args.service:
        code, data = platform.instance_paths(identifier)
        app = code / "app"
        if code.exists() or data.exists():
            raise AssertionError("Verification instance already exists")

        def cleanup() -> None:
            cleanup_service_instance(code, data, identifier, workspace)

        atexit.register(cleanup)
        from windows_setup.operations import extract_verified_payload

        manifest = json.loads((args.bundle / "bundle.json").read_text(encoding="utf-8"))
        extract_verified_payload(args.bundle / "payload.zip", code, manifest)
    files = (
        subprocess.check_output(
            [
                "git",
                "-c",
                "safe.directory=" + str(ROOT.as_posix()),
                "ls-files",
                "--cached",
                "--others",
                "--exclude-standard",
                "-z",
            ],
            cwd=ROOT,
        )
        .decode()
        .split("\0")
    )
    for name in files:
        if name and selected(name) and not args.service:
            destination = app / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, destination)
    shutil.copytree(app, trial)
    shutil.copyfile(ROOT / "beta_setup/runtime.py", trial / "_beta_runtime.py")
    make_config(trial / ".env.beta.local", 18743)
    password = secrets.token_urlsafe(24)
    values = dict(
        name="架空の検証管理者",
        email="qa@example.test",
        login="qa@example.test",
        password=password,
        confirm=password,
        actor="検証",
        approver="検証",
        reason="隔離された動作確認",
    )
    initialized = subprocess.run(
        [sys.executable, "-I", "-B", str(trial / "_beta_runtime.py"), "initialize"],
        input=(json.dumps(values) + "\n").encode(),
        capture_output=True,
        cwd=trial,
        env=clean_environment(),
        timeout=120,
    )
    assert (
        initialized.returncode == 0
        and json.loads(initialized.stdout.splitlines()[-1])["ok"]
    ), "Fictional initialization failed"
    print("Fictional trial initialized", flush=True)
    data.mkdir(parents=True)
    if args.service:
        platform.restrict_directory(data)
    keys = migrate(source, data)
    for name in (
        "config",
        "logs",
        "restore-control",
        "restore-staging",
        "restore-drills",
        "tls",
    ):
        (data / name).mkdir()
    if not args.service:
        component_dir = app / "windows_setup/components"
        component_dir.mkdir()
        for name in ("caddy.exe", "cloudflared.exe"):
            shutil.copyfile(args.components / name, component_dir / name)
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        tls_port = probe.getsockname()[1]
    lan = dict(
        facility="架空園",
        ip="127.0.0.1",
        tls="internal",
        localHostname="localhost",
        smtpHost="127.0.0.1",
        smtpPort="1",
        smtpUser="",
        smtpPassword="",
        mailFrom="qa@example.test",
        dnsToken="",
        backupPath=str(
            (data / "backups" if args.service else workspace)
            / ("open-hoikuict-" + identifier)
        ),
        retention="30",
    )
    environment = production_environment(
        lan,
        data,
        code,
        keys,
        identifier,
        "a" * 40,
        release_manifest={"archive_sha256": "b" * 64, "release_tag": "synthetic-drill"},
    )
    url = "https://localhost:" + str(tls_port)
    environment.update(
        HOIKUICT_ALLOWED_ORIGINS=url,
        HOIKUICT_PARENT_REGISTRATION_BASE_URL=url,
        HOIKUICT_STAFF_RECOVERY_BASE_URL=url,
    )
    settings = dict(
        instance=identifier,
        root=str(data),
        code=str(code),
        lan=lan,
        public=None,
        control_token=secrets.token_urlsafe(32),
        ports=ports(identifier),
        environment=environment,
    )
    (data / "config/restore-signing-key").write_bytes(secrets.token_bytes(32))
    save_secrets(data / "config/settings.bin", settings)
    atomic_json(
        data / "state.json", dict(instance=identifier, lan=lan, lan_confirmed=False)
    )
    conf = caddy_config(lan, data, identifier)
    conf["apps"]["http"]["servers"]["lan"]["listen"] = ["127.0.0.1:" + str(tls_port)]
    atomic_json(data / "config/caddy.json", conf)
    token = settings["control_token"]
    log = (workspace / "worker.log").open("wb")
    process = None

    def start():
        if args.service:
            platform.change_service(code, identifier, "start")
            return True
        return subprocess.Popen(
            [
                sys.executable,
                "-I",
                "-B",
                str(app / "windows_setup/worker_entry.py"),
                str(data),
            ],
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=log,
            env=clean_environment(),
            creationflags=subprocess.CREATE_NO_WINDOW,
        )

    def stop():
        if args.service:
            platform.change_service(code, identifier, "stop")
            return
        (data / "stop-requested").touch()
        try:
            process.wait(timeout=65)
        except subprocess.TimeoutExpired:
            process.terminate()
            process.wait(10)
            raise AssertionError("Owned service did not stop gracefully")
        assert process.returncode == 0, "Service failed; inspect isolated worker.log"

    try:
        if args.service:
            (code / "service.xml").write_text(
                service_xml(code, data, identifier), encoding="utf-8"
            )
            platform.install_service(code, data, identifier)
            account = platform.service_state(identifier)["account"]
            assert (
                account.casefold()
                == ("NT SERVICE\\" + platform.service_name(identifier)).casefold()
            ), account
        process = start()
        wait_healthy(data, token)
        cert = data / "tls/pki/authorities/local/root.crt"
        deadline = time.monotonic() + 30
        while not cert.exists() and time.monotonic() < deadline:
            time.sleep(0.2)
        context = ssl.create_default_context(cafile=str(cert))
        jar = CookieJar()
        http = build_opener(
            ProxyHandler({}), HTTPSHandler(context=context), HTTPCookieProcessor(jar)
        )
        try:
            http.open(url + "/staff/login", timeout=10)
        except HTTPError as error:
            assert error.code == 503, "Pre-activation request was not gated"
        else:
            raise AssertionError("Setup exposed the application before commit")
        (data / "ready").touch()
        with http.open(url + "/staff/login", timeout=15) as response:
            page = response.read().decode()
        csrf = re.search(r'name="csrf_token" value="([^"]+)"', page)[1]
        fields = dict(
            login_id="qa@example.test",
            password=password,
            csrf_token=csrf,
            redirect_to="/classrooms/",
        )
        with http.open(
            Request(
                url + "/staff/login",
                data=urlencode(fields).encode(),
                headers={"Origin": url},
            ),
            timeout=20,
        ) as response:
            assert response.url.endswith("/classrooms/"), (
                "Migrated administrator login failed"
            )
            assert response.headers["X-HoikuICT-Instance"] == identifier
        assert any(cookie.secure for cookie in jar), "Secure session cookie missing"
        print(
            "Production HTTPS, activation gate and migrated-password login passed",
            flush=True,
        )
        control(data, token, "/drill", {})
        deadline = time.monotonic() + 120
        while time.monotonic() < deadline:
            drill = control(data, token, "/status")["drill"]
            if drill["state"] != "running":
                break
            time.sleep(0.3)
        assert drill["state"] == "complete", drill
        print("Backup and isolated restore verification passed", flush=True)
        previous_started = control(data, token, "/status")["started_at"]
        stop()
        process = start()
        restarted = wait_healthy(data, token)
        assert restarted["started_at"] > previous_started, (
            "Service did not actually restart"
        )
        with http.open(url + "/classrooms/", timeout=15) as response:
            assert response.url.endswith("/classrooms/")
        assert control(data, token, "/status")["drill"]["state"] == "complete"
        print("Restart, session keys and completed verification persisted", flush=True)
        result = dict(
            passed=True,
            service_verified=args.service,
            workspace=str(workspace),
            checks=[
                "production HTTPS",
                "activation gate",
                "migrated password",
                "secure cookie",
                "backup",
                "isolated restore",
                "restart",
                "persistent session keys",
            ],
        )
    finally:
        if args.service:
            cleanup()
            atexit.unregister(cleanup)
        elif process and process.poll() is None:
            stop()
        log.close()
    atomic_json(workspace / "verification.json", result)
    print(json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
