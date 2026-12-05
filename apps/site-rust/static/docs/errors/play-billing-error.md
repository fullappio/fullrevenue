---
title: "What does Play Billing ERROR (6) mean?"
description: "ERROR (6) means Google Play failed internally during a billing call. It can be transient: retry with exponential backoff, and contact Google Play if it persists."
url: https://up.vocostar.com/docs/errors/play-billing-error
---

# What does Play Billing ERROR (6) mean?

Play Billing ERROR (6) means a fatal error inside Google Play during the billing call.

## Quick facts

| | |
|---|---|
| Error | `BillingClient.BillingResponseCode.ERROR` (6) |
| Where | Google Play Billing Library (`BillingResult.responseCode`) |
| What the vendor says | A fatal error occurred during the API action. |

## Cause

- Google describes it as an internal Google Play error that may be transient or caused by an unexpected condition during processing.
- The code does not say which call or condition failed, so the debug message and your own logs are the only detail.
- It is not caused by your arguments (that is `DEVELOPER_ERROR`) or by the network (that is `NETWORK_ERROR`).

## Fix

1. Retry with exponential backoff for background work; use a simple retry when the person is waiting.
2. Mind how long you retry during a user interaction, as Google advises.
3. Log the response code, debug message and Play Store version so you can report a persistent case.
4. Contact Google Play support if the error keeps coming back.

## Example

```kotlin
import com.android.billingclient.api.BillingClient
import com.android.billingclient.api.BillingResult
import kotlinx.coroutines.delay

// Google: ERROR may be transient, so back off and retry a few times, then give up and report it.
suspend fun acknowledgeWithRetry(acknowledge: suspend () -> BillingResult): BillingResult {
    var wait = 2_000L
    var result = acknowledge()
    repeat(2) {
        if (result.responseCode != BillingClient.BillingResponseCode.ERROR) return result
        delay(wait)
        wait *= 2
        result = acknowledge()
    }
    return result
}
```

*Not compiled: this Kotlin snippet was not built here because the docs repo has no Kotlin or Android toolchain. Check it against your Play Billing Library or SDK version before you ship it.*

## How the FullRevenue SDK reports it

The FullRevenue `purchases-android` fork maps `ERROR` to `PurchasesErrorCode.StoreProblemError` (code 2). See [what storeProblemError means](https://up.vocostar.com/docs/errors/sdk-store-problem-error.md).

## Related

- [What does Play Billing SERVICE_UNAVAILABLE (2) mean?](https://up.vocostar.com/docs/errors/play-billing-service-unavailable.md)
- [What does Play Billing SERVICE_DISCONNECTED (-1) mean?](https://up.vocostar.com/docs/errors/play-billing-service-disconnected.md)
- [What does storeProblemError (code 2) mean in the purchases SDK?](https://up.vocostar.com/docs/errors/sdk-store-problem-error.md)

## Source

- [Google: BillingResponseCode.ERROR](https://developer.android.com/reference/com/android/billingclient/api/BillingClient.BillingResponseCode)
- [Google: Handle BillingResult response codes](https://developer.android.com/google/play/billing/errors)
- [FullRevenue purchases-android: google/errors.kt (how the SDK maps response codes)](https://github.com/RevenueCat/purchases-android/blob/main/purchases/src/main/kotlin/com/revenuecat/purchases/google/errors.kt)

Checked: 2026-10-03
