from unittest.mock import MagicMock, patch

from shift_schedule.services.solve_jobs import recover_stale_jobs


def test_recover_stale_jobs_passes_facility_id():
    mock_session = MagicMock()
    mock_session.exec.return_value.all.return_value = []
    mock_cm = MagicMock()
    mock_cm.__enter__.return_value = mock_session
    mock_cm.__exit__.return_value = False

    with patch(
        "database_tenants.dispatcher.open_tenant_session", return_value=mock_cm
    ) as mock_open:
        count = recover_stale_jobs(facility_id="fac-001")

    assert count == 0
    mock_open.assert_called_once_with("fac-001")
