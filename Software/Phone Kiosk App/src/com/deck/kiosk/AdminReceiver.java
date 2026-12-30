package com.deck.kiosk;

import android.app.admin.DeviceAdminReceiver;

/** Required so the app can become device owner, which unlocks true kiosk mode. */
public class AdminReceiver extends DeviceAdminReceiver {
}
