"""Network-specific invoices and the unified public purchase API."""
import json
from unittest.mock import AsyncMock
import pytest
from FragmentAPI import FragmentClient, ExternalInvoice
from FragmentAPI.exceptions import FragmentAPIError, ParseError
from FragmentAPI.utils.external import _fetch
from FragmentAPI.utils.validation import normalize_payment_method


@pytest.mark.parametrize(('method','network','chain'), [('usdt_tron','tron',728126428),('usdt_eth','evm',1),('usdt_pol','evm',137),('usdc_base','evm',8453)])
async def test_external_invoice_networks(monkeypatch,method,network,chain):
    state={'invoiceReqId':'id','invoiceAddress':'recipient','invoiceToken':'contract','invoiceChainId':chain,'invoiceNetwork':network,'invoiceAmount':'0x362b30','invoiceTokenDecimals':6}
    monkeypatch.setattr('FragmentAPI.utils.external.FragmentTransport.get_text',AsyncMock(return_value='ajInit('+json.dumps({'state':state})+');'))
    invoice=await _fetch(None,'https://fragment.com/stars/buy',method)
    assert isinstance(invoice,ExternalInvoice)
    assert invoice.invoice_amount_raw==3550000
    assert invoice.invoice_network==network
    assert invoice.invoice_chain_name==('TRON' if network=='tron' else {'usdt_eth':'ETH','usdt_pol':'POL','usdc_base':'BASE'}[method])


async def test_tron_network_mismatch_rejected(monkeypatch):
    state={'invoiceReqId':'id','invoiceAddress':'recipient','invoiceToken':'contract','invoiceChainId':1,'invoiceNetwork':'evm','invoiceAmount':'0x01'}
    monkeypatch.setattr('FragmentAPI.utils.external.FragmentTransport.get_text',AsyncMock(return_value='ajInit('+json.dumps({'state':state})+');'))
    with pytest.raises(FragmentAPIError,match='network'):
        await _fetch(None,'https://fragment.com/stars/buy','usdt_tron')


@pytest.mark.parametrize("chain_id", [56, 1])
async def test_bsc_invoice_without_explicit_precision(monkeypatch, chain_id):
    state = {
        "invoiceReqId": "id",
        "invoiceAddress": "recipient",
        "invoiceToken": "0x55d398326f99059ff775485246999027b3197955",
        "invoiceChainId": chain_id,
        "invoiceNetwork": "evm",
        "invoiceAmount": "0xa688906bd8b0000",
    }
    monkeypatch.setattr(
        "FragmentAPI.utils.external.FragmentTransport.get_text",
        AsyncMock(return_value="ajInit(" + json.dumps({"state": state}) + ");"),
    )
    url = "https://fragment.com/stars/buy"
    if chain_id != 56:
        with pytest.raises(FragmentAPIError, match="network"):
            await _fetch(None, url, "usdt_bsc")
        return
    invoice = await _fetch(None, url, "usdt_bsc")
    assert invoice.invoice_chain_name == "BSC"
    assert invoice.token_symbol == "USDT"
    assert invoice.token_decimals == 18
    assert invoice.invoice_amount_raw == 750_000_000_000_000_000
    assert invoice.invoice_amount == 0.75


def test_removed_purchase_adapters():
    for name in ('purchase_stars','purchase_premium','topup_gram','topup_ton','batch_purchase','list_sessions'):
        assert not hasattr(FragmentClient,name)
    assert normalize_payment_method('usdt_tron')=='usdt_tron'


async def test_external_flow_initializes_payment_link(monkeypatch):
    from FragmentAPI.methods import purchases
    invoice=ExternalInvoice(req_id='id',invoice_address='address',invoice_token='token',invoice_chain_id=728126428,invoice_chain_name='TRON',invoice_network='tron',invoice_amount_hex='0x01',invoice_amount_raw=1,invoice_amount=.000001,token_symbol='USDT',token_decimals=6,expires_at=0,payment_method='usdt_tron',page_url='https://fragment.com/stars/buy')
    methods=[]
    async def call(method,data,**kwargs):
        methods.append(method)
        if method=='searchStarsRecipient':return {'found':{'recipient':'resolved'}}
        if method=='initBuyStarsRequest':return {'req_id':'id'}
        return {'ok':True}
    async def fetch(*args,**kwargs):
        assert methods[-1]=='getBuyStarsLink'
        return invoice
    monkeypatch.setattr(purchases,'fetch_external_invoice',fetch)
    async with FragmentClient() as client:
        client.call=AsyncMock(side_effect=call)
        result=await client.purchase('stars','recipient',50,payment_method='usdt_tron')
        assert result.invoice is invoice
        assert not client.has_wallet


@pytest.mark.parametrize("invoice_id", ["ads-request", "other-request"])
async def test_ads_external_recharge_reloads_the_scoped_payment_page(monkeypatch, invoice_id):
    state = {
        "invoiceReqId": invoice_id,
        "invoiceAddress": "recipient",
        "invoiceToken": "token",
        "invoiceChainId": 8453,
        "invoiceAmount": "0x0f4240",
        "status": "pending",
    }
    load = AsyncMock(return_value="ajInit(" + json.dumps({"state": state}) + ");")
    monkeypatch.setattr("FragmentAPI.utils.external.FragmentTransport.get_text", load)
    url = "https://fragment.com/ads/pay?account=account%26sample"
    async with FragmentClient() as client:
        api = AsyncMock(side_effect=[{}, {"req_id": "ads-request", "evm": True}])
        client._api = api
        if invoice_id != "ads-request":
            with pytest.raises(FragmentAPIError, match="does not match"):
                await client.recharge_ads("account&sample", 10, payment_method="usdc_base")
        else:
            result = await client.recharge_ads("account&sample", 10, payment_method="usdc_base")
            assert result.invoice.invoice_amount_raw == 1_000_000
            assert result.invoice.status == "pending"
            assert result.amount == 10
        load.assert_awaited_once_with(url)
        assert [call.args[0] for call in api.await_args_list] == ["updateAdsState", "initAdsRechargeRequest"]
        api.assert_awaited_with("initAdsRechargeRequest", {
            "account": "account&sample", "amount": 10, "payment_method": "usdc_base",
        }, url)


async def test_external_invoice_status_uses_request_id_and_scoped_page(monkeypatch):
    state = {
        "invoiceReqId": "id", "invoiceAddress": "address", "invoiceToken": "token",
        "invoiceChainId": 8453, "invoiceAmount": "0x01", "status": "pending",
    }
    monkeypatch.setattr(
        "FragmentAPI.utils.external.FragmentTransport.get_text",
        AsyncMock(return_value="ajInit(" + json.dumps({"state": state}) + ");"),
    )
    url = "https://fragment.com/stars/buy"
    invoice = await _fetch(None, url, "usdc_base")
    async with FragmentClient() as client:
        api = AsyncMock(side_effect=[{"status": "underpaid"}, {"status": "done"}, {"status": "done", "req_id": "other"}])
        client._api = api
        status = await client.get_external_invoice_status(invoice)
        assert status.status == "underpaid" and not status.paid
        api.assert_awaited_with("checkInvoiceStatus", {"req_id": "id", "status": "pending"}, url)
        assert (await client.get_external_invoice_status(invoice, previous_status=status.status)).paid
        api.assert_awaited_with("checkInvoiceStatus", {"req_id": "id", "status": "underpaid"}, url)
        with pytest.raises(ParseError, match="different invoice"):
            await client.get_external_invoice_status(invoice)
