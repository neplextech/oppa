package com.neplextech.oppa.mobile

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import app.tauri.plugin.Channel
import app.tauri.plugin.JSObject
import java.lang.ref.WeakReference

/**
 * Process-wide link between native components and the Rust agent runtime.
 *
 * The Rust runtime lives as long as the process, independently of the
 * activity. It registers [channel] once; native components such as the
 * foreground service send events through it without touching the activity.
 */
internal object AgentBridge {
    @Volatile
    private var channel: Channel? = null

    /** Whether a Rust runtime registered its event channel in this process. */
    val runtimeAttached: Boolean
        get() = channel != null

    fun attach(handler: Channel) {
        channel = handler
        // The first activity is created before Rust can listen; replay it.
        // The receiver ignores generations it already knows.
        ActivityRegistry.replayCurrent()
    }

    /** The newest live activity, used for intents and permission prompts. */
    val activity: Activity?
        get() = ActivityRegistry.current()

    fun send(type: String) {
        send(JSObject().put("type", type))
    }

    fun send(event: JSObject) {
        val handler = channel ?: return
        try {
            handler.send(event)
        } catch (error: Exception) {
            Logs.warn("event ${event.optString("type")} could not be delivered: ${error.javaClass.simpleName}")
        }
    }
}

/**
 * Tracks the host activity instances of this process.
 *
 * The foreground service can keep the process alive while Android destroys
 * and recreates the activity. Android may also destroy the replaced activity
 * only after its successor was created, so every instance gets a
 * monotonically increasing generation and the Rust host can tell current,
 * duplicate and stale lifecycle events apart.
 */
internal object ActivityRegistry {
    private class Entry(val generation: Long, val wryId: Int, activity: Activity) {
        val activity = WeakReference(activity)
    }

    private val lock = Any()
    private val live = ArrayList<Entry>()
    private var lastGeneration = 0L

    /** Lowest Wry activity id assigned or seen in this process. */
    private var wryIdFloor = Int.MAX_VALUE

    /** Wry ids of activities destroyed for a configuration change. */
    private val changingIds = HashSet<Int>()

    /**
     * Gives a new activity a Wry id that has never been used in this process.
     *
     * Wry derives the id from the launch intent and falls back to `0` when
     * the intent carries any other extra, so two activities could share an
     * id; the late destroy of the old one would then remove the new one's
     * native state. Tao and Wry also pick the lowest id when they need "an"
     * activity, so ids decrease: the newest activity is always chosen.
     */
    fun assignWryId(intent: Intent, savedInstanceState: Bundle?) {
        // A saved state already names the id Wry must reuse.
        if (savedInstanceState != null) return
        val id = synchronized(lock) {
            wryIdFloor -= 1
            wryIdFloor
        }
        intent.putExtra(WRY_ACTIVITY_ID_KEY, id)
    }

    fun created(activity: Activity, wryId: Int, savedInstanceState: Bundle?): JSObject {
        val event = synchronized(lock) {
            if (wryId < wryIdFloor) wryIdFloor = wryId
            // Wry keeps the web view of an activity recreated for a
            // configuration change and attaches it to the replacement.
            val restored = savedInstanceState != null && changingIds.remove(wryId)
            val entry = Entry(++lastGeneration, wryId, activity)
            live.add(entry)
            Logs.info("activity ${entry.generation} created (live ${live.size}, restored $restored)")
            createdEvent(entry, restored)
        }
        return event
    }

    fun destroyed(activity: Activity): JSObject? = synchronized(lock) {
        val entry = live.firstOrNull { it.activity.get() === activity } ?: return null
        live.remove(entry)
        val changing = activity.isChangingConfigurations
        if (changing) changingIds.add(entry.wryId)
        Logs.info("activity ${entry.generation} destroyed (live ${live.size}, changing $changing)")
        JSObject()
            .put("type", "activityDestroyed")
            .put("generation", entry.generation)
            .put("changingConfigurations", changing)
            .put("liveActivities", live.size)
    }

    /** The newest activity that is neither finishing nor destroyed. */
    fun current(): Activity? = synchronized(lock) {
        live.asReversed().firstNotNullOfOrNull { entry ->
            entry.activity.get()?.takeUnless { it.isFinishing || it.isDestroyed }
        }
    }

    fun replayCurrent() {
        val event = synchronized(lock) {
            live.lastOrNull()?.let { createdEvent(it, false) }
        } ?: return
        AgentBridge.send(event)
    }

    private fun createdEvent(entry: Entry, restored: Boolean): JSObject = JSObject()
        .put("type", "activityCreated")
        .put("generation", entry.generation)
        .put("restoredWebView", restored)

    /** Intent extra Wry reads its activity id from (`WryActivity.kt`). */
    private const val WRY_ACTIVITY_ID_KEY = "__wryActivityId"
}

/**
 * Entry point for the host activity. `MainActivity` reports every instance
 * so the Rust host can give a recreated activity its own web view window,
 * and so native operations always target the live activity.
 */
object OppaActivityHost {
    /** Call from `onCreate` **before** `super.onCreate`. */
    @JvmStatic
    fun beforeActivityCreated(activity: Activity, savedInstanceState: Bundle?) {
        ActivityRegistry.assignWryId(activity.intent, savedInstanceState)
    }

    /**
     * Call from `onCreate` after `super.onCreate` registered the activity
     * with Tauri. [wryId] is `WryActivity.id`.
     */
    @JvmStatic
    fun onActivityCreated(activity: Activity, wryId: Int, savedInstanceState: Bundle?) {
        AgentBridge.send(ActivityRegistry.created(activity, wryId, savedInstanceState))
    }

    /** Call from `onDestroy`. */
    @JvmStatic
    fun onActivityDestroyed(activity: Activity) {
        ActivityRegistry.destroyed(activity)?.let(AgentBridge::send)
    }

    /** Forward from `onRequestPermissionsResult`. */
    @JvmStatic
    fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        PermissionRequests.complete(requestCode, permissions, grantResults)
    }
}

internal object Logs {
    private const val TAG = "OppaMobile"

    fun warn(message: String) {
        android.util.Log.w(TAG, message)
    }

    fun info(message: String) {
        android.util.Log.i(TAG, message)
    }
}
