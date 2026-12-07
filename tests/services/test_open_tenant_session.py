from sqlmodel import Session

from database_tenants.dispatcher import open_tenant_session


def test_open_tenant_session_none_returns_closable_session():
    session = open_tenant_session(None)
    try:
        assert isinstance(session, Session)
    finally:
        session.close()
