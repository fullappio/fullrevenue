---
title: "How do I add in-app purchases to a Unity game with FullRevenue?"
description: "Add the FullRevenue SDK for Unity from OpenUPM, put the Purchases component on a GameObject and fill in your app's keys. On FullRevenue Cloud nothing else is needed; a self-hosted server also goes in the Proxy URL field."
url: https://up.vocostar.com/docs/sdks/unity
---

# How do I add in-app purchases to a Unity game with FullRevenue?

> **FullRevenue today:** FullRevenue publishes no build of this SDK. Install the stock RevenueCat SDK, set its proxy URL to `https://up.vocostar.com` (`https://up.mabza.dev` for the `dev` instance) before `configure`, and leave entitlement verification `disabled`. Where this page names a FullRevenue fork, release or default host, it describes the former RevenueDot builds. Only Flutter has a FullRevenue SDK ([Flutter](/docs/sdks/flutter)).

Add the FullRevenue SDK for Unity from OpenUPM, put the **Purchases** component on a GameObject, and fill in your app's Apple and Google keys from FullRevenue in the Inspector. On FullRevenue Cloud nothing else is needed. A self-hosted server also goes in the component's **Proxy URL** field.

## Install the FullRevenue SDK and pass your key
**Version 9.11.1 is on [OpenUPM](https://openupm.com/packages/com.revenuecat.purchases-unity/).** The source is [github.com/RevenueCat/purchases-unity](https://github.com/RevenueCat/purchases-unity).

Add Google's [External Dependency Manager for Unity](https://openupm.com/packages/com.google.external-dependency-manager/) (EDM4U) first, then the SDK. EDM4U downloads the native iOS and Android libraries the SDK calls. The SDK's package declares no dependencies, so it does not install EDM4U for you. RevenueCat's [Unity install guide](https://www.revenuecat.com/docs/getting-started/installation/unity) has the same step.
```bash
openupm add com.google.external-dependency-manager
openupm add com.revenuecat.purchases-unity
```
Or, without OpenUPM, import EDM4U from its [releases](https://github.com/googlesamples/unity-jar-resolver/releases), then open **Window > Package Manager > + > Add package from git URL** and enter:
```
https://github.com/RevenueCat/purchases-unity.git?path=RevenueCat#9.11.1
```
The paywall package (`RevenueCatUI` folder) installs from git, as upstream. EDM4U pulls the native side, FullRevenue's [hybrid common](https://up.vocostar.com/docs/sdks/hybrid-common.md) 19.4.1: the `PurchasesHybridCommon` pod and `com.revenuecat.purchases:purchases-hybrid-common`. We have not run the package in the Unity editor yet.

Then, on the GameObject with the **Purchases** component, set these Inspector fields:

| Inspector field | FullRevenue Cloud | Self-hosted server |
|---|---|---|
| Revenue Cat API Key Apple / Google | the `appl_` and `goog_` keys from FullRevenue | the same |
| Proxy URL (under **Advanced**) | empty | `https://fullrevenue.example.com` |
| Entitlement Verification Mode | the default | Disabled |

- The FullRevenue SDK is built from RevenueCat's open-source SDK (MIT license), so the component and the C# namespace keep RevenueCat's names (`using RevenueCat;`) and your code calls `Purchases`. It sends every request to FullRevenue and needs no RevenueCat account.
- **On FullRevenue Cloud** the SDK already calls `https://up.vocostar.com`, so leave **Proxy URL** empty. It trusts FullRevenue Cloud's response-signing key.
- **Self-hosting:** set **Proxy URL** to your server and **Entitlement Verification Mode** to **Disabled**. Your server signs with its own key, which this build does not trust, so the default (Informational) would log every response as a failed check. To verify against your own server, build the SDKs with your public key. See [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md).
- Unity has no public `SetProxyURL` method, so the field is the only way to set the proxy. The component applies it before it configures the SDK, also when you configure from code.

**Configure from code** if you prefer (**Use Runtime Setup** checked). The Proxy URL field still applies: `Purchases.Start()` sets it before it checks that box. The field's tooltip says otherwise, but the code applies it. Your script must run after `Purchases.Start()`, which also creates the native wrapper; calling `Configure` before it throws a `NullReferenceException`. `[DefaultExecutionOrder(100)]` makes Unity call your `Start()` after it.
```csharp
using UnityEngine;

// Runs after Purchases.Start(), which creates the native wrapper and applies the Proxy URL field.
[DefaultExecutionOrder(100)]
[RequireComponent(typeof(Purchases))]
public class Store : MonoBehaviour
{
    void Start()
    {
        // Needs "Use Runtime Setup" checked on the Purchases component.
        var purchases = GetComponent<Purchases>();
        purchases.Configure(Purchases.PurchasesConfiguration.Builder.Init("appl_...")
            // Only when you self-host: your server signs with its own key. On FullRevenue Cloud, leave this line out.
            .SetEntitlementVerificationMode(Purchases.EntitlementVerificationMode.Disabled)
            .Build());
    }
}
```

## Check an entitlement and make a purchase
Check the entitlement your app unlocks, here `pro`, then buy a package from the current offering, the set of products your paywall shows.
```csharp
var purchases = GetComponent<Purchases>();

purchases.GetCustomerInfo((customerInfo, error) =>
{
    if (error != null) return;
    bool isPro = customerInfo.Entitlements.Active.ContainsKey("pro");
});

purchases.GetOfferings((offerings, error) =>
{
    if (error != null || offerings.Current == null) return;
    var package = offerings.Current.AvailablePackages[0];
    purchases.PurchasePackage(package, result =>
    {
        if (result.UserCancelled || result.Error != null) return;
        bool nowPro = result.CustomerInfo.Entitlements.Active.ContainsKey("pro");
    });
});
```

## Test Store
Create a `test_store` app in FullRevenue and use its `test_...` key.
- Purchases only run on an iOS or Android device or simulator. In the Unity Editor the SDK uses a no-op wrapper and makes no requests.
- Native SDKs accept `test_` keys only in debug builds.
- iOS: servers older than the 2026-09-30 fix could not serve Test Store products to the native iOS SDK. See [iOS](https://up.vocostar.com/docs/sdks/ios.md#test-store).
- Test Store prices come from each product's Test Store price. Set it in the dashboard (Product catalog, Edit product) or with `test_store_price` on `POST /v2/projects/{project_id}/products`; a product without one shows 0.

More: [Test Store](https://up.vocostar.com/docs/guides/test-store.md).

## Switching from RevenueCat? Keep your SDK and change one line
A game that ships RevenueCat's Unity SDK can keep it. In the Inspector, on the GameObject with the **Purchases** component, set **Proxy URL** to FullRevenue (`https://up.vocostar.com` on FullRevenue Cloud, or your own server) and **Entitlement Verification Mode** to **Disabled**.

| Inspector field | Before | After |
|---|---|---|
| Proxy URL (under **Advanced**) | empty | `https://fullrevenue.example.com` |
| Entitlement Verification Mode | Informational | Disabled |
| Revenue Cat API Key Apple / Google | your RevenueCat keys | the `appl_` and `goog_` keys from FullRevenue, or the RevenueCat keys if the [importer](https://up.vocostar.com/docs/migrate/importer.md) kept them |

- **Turn entitlement verification off.** RevenueCat's SDK checks signatures with RevenueCat's key. The Inspector offers **Disabled** and **Informational**, and the default is Informational. It logs every FullRevenue response as a failed check but still grants access. Choose **Disabled**. See [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md).
- **Or install the FullRevenue SDK in the same release.** C# namespaces and assembly names stay the same, so `using RevenueCat;` keeps working. See [Install the FullRevenue SDK](#install-the-fullrevenue-sdk-and-pass-your-key).

**Sync once** on the first launch of the update, so current subscribers keep access:
```csharp
// Once, after this update: send purchases made while the app talked to RevenueCat.
GetComponent<Purchases>().SyncPurchases();
```

If you configure from code, the whole change fits in one diff:
```diff
 var purchases = GetComponent<Purchases>();
-purchases.Configure(Purchases.PurchasesConfiguration.Builder.Init("appl_...").Build());
+purchases.Configure(Purchases.PurchasesConfiguration.Builder.Init("appl_...")
+    .SetEntitlementVerificationMode(Purchases.EntitlementVerificationMode.Disabled)
+    .Build());
+// Once, after this update: send purchases made while the app talked to RevenueCat.
+purchases.SyncPurchases();
```
The full order of steps is in [Migrate from RevenueCat](https://up.vocostar.com/docs/migrate.md).

## Examples
There is no Unity example yet.

## Related
- [All SDKs](https://up.vocostar.com/docs/sdks.md)
- [Hybrid common](https://up.vocostar.com/docs/sdks/hybrid-common.md)
- [Trusted Entitlements](https://up.vocostar.com/docs/guides/trusted-entitlements.md)
- [Test Store](https://up.vocostar.com/docs/guides/test-store.md)
