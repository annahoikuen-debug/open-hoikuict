from shift_schedule.services.solve_jobs import _format_user_error_message


def test_format_user_error_message_timeout():
    msg = _format_user_error_message(TimeoutError("solver timed out after 120s"))
    assert "制限時間" in msg
    assert "timeout" not in msg.lower()
    assert "Traceback" not in msg


def test_format_user_error_message_infeasible():
    msg = _format_user_error_message(RuntimeError("Model is infeasible"))
    assert "組み合わせが見つかりませんでした" in msg
    assert "infeasible" not in msg.lower()


def test_format_user_error_message_generic():
    msg = _format_user_error_message(ValueError("internal KeyError: 'foo'"))
    assert "予期しないエラー" in msg
    assert "KeyError" not in msg
    assert "Traceback" not in msg
