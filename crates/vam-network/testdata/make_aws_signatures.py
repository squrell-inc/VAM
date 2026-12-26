#!/usr/bin/env python3
"""Makes `aws_signatures.json`: requests signed by botocore, Amazon's own Python library.

    pip install botocore==1.45.8
    python3 make_aws_signatures.py > aws_signatures.json

`url` is what an agent writes and `sent_url` what leaves. The key is the one of AWS's own examples.
"""
import datetime
import hashlib
import json
import sys
from unittest import mock
from urllib.parse import quote, unquote_to_bytes, urlsplit

import botocore
import botocore.auth
from botocore.awsrequest import AWSRequest
from botocore.credentials import Credentials

KEY_ID = "AKIAIOSFODNN7EXAMPLE"
SECRET = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"
PATH_AS_SENT = {"s3", "s3-outposts", "s3-object-lambda"}


def encoded(text):
    return quote(unquote_to_bytes(text), safe="-_.~")


def sent_url(url):
    parts = urlsplit(url)
    path = "/".join(encoded(part) for part in (parts.path or "/").split("/"))
    pairs = [p for p in parts.query.split("&") if p]
    query = "&".join("=".join(encoded(t.replace("+", " ")) for t in p.split("=", 1)) for p in pairs)
    return f"{parts.scheme}://{parts.netloc}{path}" + (f"?{query}" if query else "")


def case(name, service, method, url, headers=None, body="", region="eu-west-1", time=1798761845):
    sent = sent_url(url)
    now = datetime.datetime.fromtimestamp(time, datetime.timezone.utc)
    signed = dict(headers or {})
    signed["x-amz-content-sha256"] = hashlib.sha256(body.encode()).hexdigest()
    request = AWSRequest(method=method, url=sent, headers=signed, data=body.encode())
    signer = botocore.auth.S3SigV4Auth if service in PATH_AS_SENT else botocore.auth.SigV4Auth
    with mock.patch.object(botocore.auth, "get_current_datetime", lambda *a, **k: now):
        signer(Credentials(KEY_ID, SECRET), service, region).add_auth(request)
    return {
        "name": name,
        "service": service,
        "region": region,
        "time": time,
        "method": method,
        "url": url,
        "headers": headers or {},
        "body": body,
        "sent_url": sent,
        "authorization": request.headers["Authorization"],
    }


CASES = [
    case(
        "s3: list with a query", "s3", "GET",
        "https://photos.s3.eu-west-1.amazonaws.com/?prefix=a+b/c&list-type=2&delimiter=%2F&acl&marker=&tag=b&tag=a",
    ),
    case(
        "s3: save a file", "s3", "PUT",
        "https://photos.s3.eu-west-1.amazonaws.com//my file+1%2F2:ü.txt",
        {"Content-Type": 'text/plain;  charset="utf-8"', "X-Amz-Meta-Owner": "  ada   lovelace ", "x-amz-acl": "private"},
        "héllo\n",
    ),
    case(
        "dynamodb: read an item", "dynamodb", "POST", "https://dynamodb.us-east-1.amazonaws.com",
        {"content-type": "application/x-amz-json-1.0", "x-amz-target": "DynamoDB_20120810.GetItem"},
        '{"TableName":"people","Key":{"id":{"S":"1"}}}', region="us-east-1",
    ),
    case(
        "lambda: a path with encoded letters", "lambda", "POST",
        "https://lambda.eu-west-1.amazonaws.com/2015-03-31/functions/arn%3Aaws%3Alambda%3Aeu-west-1%3A123456789012%3Afunction%3Ahello/invocations?Qualifier=$LATEST",
        {"Content-Type": "application/json", "X-Amz-Invocation-Type": "RequestResponse"}, "{}",
    ),
    case(
        "execute-api: repeated slashes, another port", "execute-api", "DELETE",
        "https://abc123.execute-api.eu-west-1.amazonaws.com:8443/prod//items/a b%2Fc/?q=1=2&q=%C3%BC&Q=~*'",
        time=1767225600,
    ),
]


def main():
    out = {
        "madeWith": f"botocore {botocore.__version__}",
        "accessKeyId": KEY_ID,
        "secret": SECRET,
        "cases": CASES,
    }
    json.dump(out, sys.stdout, indent=2, ensure_ascii=False)
    print()


if __name__ == "__main__":
    main()
