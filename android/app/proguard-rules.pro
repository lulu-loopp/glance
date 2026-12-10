# The p2p library calls back into the app by name: what signs as the phone's certificate (see Across.Signs).
-keep interface dev.weiyi.glance.remote.Across$Signs { *; }
-keep class * implements dev.weiyi.glance.remote.Across$Signs { *; }
