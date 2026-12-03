"""Hash recovery transport tests."""

from types import SimpleNamespace
from unittest.mock import AsyncMock

import pytest

from FragmentAPI.exceptions import (
    AboveMaximumError,
    AmountError,
    BelowMinimumError,
    FragmentAPIError,
    InvoiceExpiredError,
    PaidMessageLimitError,
    SessionExpiredError,
    WalletAlreadyLinkedError,
)
from FragmentAPI.utils.http import FragmentTransport, raise_api_error


def response(data: dict) -> SimpleNamespace:
    """Create a minimal curl-compatible JSON response."""
    return SimpleNamespace(
        status_code=200,
        url="https://fragment.com/api",
        json=lambda: data,
    )


def test_server_error_uses_standard_api_exception() -> None:
    """Preserve server error text without the removed verification classifier."""
    with pytest.raises(FragmentAPIError, match="Operation unavailable") as caught:
        raise_api_error({"error": "Operation unavailable", "need_verify": True})
    assert type(caught.value) is FragmentAPIError


@pytest.mark.parametrize(
    ("message", "error", "bounds"),
    [
        ("You can buy a minimum of 35&#8239;000 Stars", BelowMinimumError, {"minimum": 35000}),
        ("You can choose up to 5 winners", AboveMaximumError, {"maximum": 5}),
        ("Enter amount from 50 to 10,000,000", AmountError, {"minimum": 50, "maximum": 10000000}),
    ],
)
def test_typed_limits(message, error, bounds) -> None:
    with pytest.raises(error) as caught:
        raise_api_error({"error": message})
    for name, value in bounds.items():
        assert getattr(caught.value, name) == value
    assert issubclass(BelowMinimumError, PaidMessageLimitError)


def test_session_and_invoice_errors_use_operation_context() -> None:
    with pytest.raises(SessionExpiredError, match="stel_ton_token"):
        raise_api_error({"need_ton": True}, method="initBuyStarsRequest")
    with pytest.raises(InvoiceExpiredError):
        raise_api_error({"error": "Session expired"}, method="getBuyStarsLink")
    with pytest.raises(WalletAlreadyLinkedError):
        raise_api_error({"error": "This wallet is already linked"}, method="linkWallet")
    with pytest.raises(FragmentAPIError, match="You aren't an owner") as caught:
        raise_api_error({"error": "You aren&#39;t an owner"}, method="getAssetsList")
    assert type(caught.value) is FragmentAPIError


async def test_bad_hash_refreshes_once() -> None:
    """Refresh and retry only after an explicit rejected request."""
    session = SimpleNamespace(
        post=AsyncMock(side_effect=[
            response({"error": "Bad request"}),
            response({"ok": True}),
        ])
    )
    transport = FragmentTransport(session)
    transport.hash = AsyncMock(side_effect=["old", "new"])
    result = await transport.call("searchAuctions", {"type": "gifts"})
    assert result == {"ok": True}
    assert session.post.await_count == 2
    assert transport.hash.await_args_list[1].kwargs["force"] is True


async def test_payload_method_cannot_replace_selected_method() -> None:
    """Use the explicit method argument rather than an injected data field."""
    session = SimpleNamespace(post=AsyncMock(return_value=response({"ok": True})))
    transport = FragmentTransport(session)
    transport.hash = AsyncMock(return_value="hash")
    await transport.call("searchAuctions", {"method": "tonTerminateSession"})
    assert session.post.await_args.kwargs["data"]["method"] == "searchAuctions"
