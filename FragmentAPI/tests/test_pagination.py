"""Regression coverage for marketplace iterators and account history pages."""

from unittest.mock import AsyncMock

import pytest

from FragmentAPI import ConfigurationError, FragmentClient, GiftsResult, ParseError


async def test_iter_gifts_retains_filters_and_stops_at_limit():
    async with FragmentClient() as client:
        search = AsyncMock(side_effect=[
            GiftsResult(items=[{"slug": "one"}], next_offset=10),
            GiftsResult(items=[{"slug": "two"}, {"slug": "three"}], next_offset=20),
        ])
        client.search_gifts = search
        traits = {"Model": ["Test"]}
        result = [item["slug"] async for item in client.iter_gifts(
            collection="sample", view="list", attr=traits, limit=2,
        )]
        assert result == ["one", "two"]
        assert [call.args[-1] for call in search.await_args_list] == [None, 10]
        assert all(call.args[1:6] == ("sample", None, None, "list", traits)
                   for call in search.await_args_list)


async def test_marketplace_iterators_guard_limits_and_repeated_cursors():
    async with FragmentClient() as client:
        api = AsyncMock(return_value={"html": "", "next_offset_id": "more"})
        client._api = api
        assert [row async for row in client.iter_usernames(limit=0)] == []
        with pytest.raises(ConfigurationError):
            _ = [row async for row in client.iter_usernames(limit=-1)]
        api.assert_not_awaited()
        with pytest.raises(ParseError, match="repeated"):
            _ = [row async for row in client.iter_numbers()]
        assert [call.args[1].get("offset_id") for call in api.await_args_list] == [None, "more"]


def _premium_row(username):
    return (
        f'<tr><td class="tm-inline-nowrap">@{username}</td>'
        '<td class="tm-nowrap">3 months</td><td class="icon-ton">10</td></tr>'
    )


def _bid_row(name):
    return (
        f'<tr class="tm-row-selectable"><td><a href="/username/{name}">{name}</a></td>'
        '<td class="icon-ton">10</td></tr>'
    )


@pytest.mark.parametrize(("method", "pager", "row"), [
    ("getPremiumHistory", "js-load-more-rows", _premium_row),
    ("getBidsHistory", "js-load-more-bids", _bid_row),
])
async def test_account_history_reads_partial_pages(method, pager, row):
    first = (
        f'<table><tbody>{row("first")}</tbody>'
        f'<tfoot><tr><td><a class="{pager}" data-next-offset="more">More</a></td></tr></tfoot></table>'
    )
    async with FragmentClient() as client:
        client._require_account = lambda _: None
        client._page = AsyncMock(return_value={"h": first, "s": {"type": "tab", "tonRate": 2}})
        api = AsyncMock(return_value={"body": row("second"), "foot": ""})
        client._api = api
        if method == "getPremiumHistory":
            assert [item.recipient for item in await client.get_premium_history()] == ["first", "second"]
        else:
            bids = await client.get_my_bids()
            assert [item.slug for item in bids.items] == ["username/first", "username/second"]
            assert bids.total_count == 2
            assert bids.gram_rate == 2
        api.assert_awaited_once_with(method, {"type": "tab", "offset_id": "more"}, client._page.call_args.args[0])
