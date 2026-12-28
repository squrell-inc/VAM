# Lab handler: takes {"action", "input", "state"} on stdin, prints {"message", "state"}.
import json, sys
r = json.load(sys.stdin); s, i = r["state"], r["input"]
if r["action"] == "add_expense":
    amount = round(float(i["amount"]), 2)
    s["expenses"].insert(0, {"id": max([e["id"] for e in s["expenses"]] + [0]) + 1, "date": r["today"], "note": i["note"],
                             "category": i["category"], "amount": amount, "status": "pending"})
    s["balance"] = round(s["balance"] - amount, 2); s["month_spend"] = round(s["month_spend"] + amount, 2)
    for c in s["by_category"]:
        if c["name"] == i["category"]: c["total"] = round(c["total"] + amount, 2)
elif r["action"] == "approve":
    for e in s["expenses"]:
        if e["id"] == int(i["id"]): e["status"] = "approved"
print(json.dumps({"message": "Saved", "state": s}))
