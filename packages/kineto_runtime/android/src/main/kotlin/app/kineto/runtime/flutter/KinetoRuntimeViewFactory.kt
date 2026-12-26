package app.kineto.runtime.flutter

import android.content.Context
import android.util.Log
import android.view.View
import app.kineto.runtime.KinetoAudioDirector
import app.kineto.runtime.KinetoAudioLibrary
import app.kineto.runtime.KinetoPlayer
import app.kineto.runtime.KinetoPlayerView
import app.kineto.runtime.KinetoRuntimeException
import app.kineto.runtime.KinetoSoundSource
import app.kineto.runtime.KinetoTimelineAudio
import io.flutter.FlutterInjector
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import io.flutter.plugin.common.StandardMessageCodec
import io.flutter.plugin.platform.PlatformView
import io.flutter.plugin.platform.PlatformViewFactory

internal class KinetoRuntimeViewFactory(
    private val messenger: BinaryMessenger,
) : PlatformViewFactory(StandardMessageCodec.INSTANCE) {
    override fun create(context: Context, viewId: Int, args: Any?): PlatformView {
        val params = args as? Map<*, *> ?: emptyMap<Any, Any>()
        return KinetoRuntimePlatformView(
            context = context,
            handle = (params["handle"] as? Number)?.toLong() ?: 0L,
            autoplay = params["autoplay"] as? Boolean ?: true,
            sounds = params["sounds"] as? Map<*, *>,
            reports = MethodChannel(messenger, "kineto/runtime_player/$viewId"),
        )
    }
}

/**
 * The runtime's own [KinetoPlayerView], so Flutter and native Android hosts play
 * through one code path, audio included.
 *
 * [handle] is a reference Dart retained for this view (`native_view_io.dart`). The
 * view owns it from here: Dart can dispose its player while this keeps drawing.
 */
private class KinetoRuntimePlatformView(
    context: Context,
    handle: Long,
    autoplay: Boolean,
    sounds: Map<*, *>?,
    reports: MethodChannel,
) : PlatformView {
    private val player = if (handle == 0L) null else KinetoPlayer.adopt(handle)
    private val view = KinetoPlayerView(context).also {
        it.autoplay = autoplay
        it.onError = { error ->
            reports.invokeMethod(
                "error",
                mapOf("status" to error.status.ordinal, "message" to error.message),
            )
        }
        it.player = player
        if (player != null && sounds != null) attachSounds(context, it, player, sounds)
    }

    override fun getView(): View = view

    override fun dispose() {
        view.audio = null
        view.timelineAudio = null
        view.player = null
        player?.close()
    }
}

/** `KinetoSounds.toCreationParams()` from Dart, played by the native directors. */
private fun attachSounds(
    context: Context,
    view: KinetoPlayerView,
    player: KinetoPlayer,
    sounds: Map<*, *>,
) {
    val library = KinetoAudioLibrary()
    bindAll(sounds["byEventId"]) { key, source -> library.bindEventId(key, source) }
    bindAll(sounds["byName"]) { key, source -> library.bindName(key, source) }
    bindAll(sounds["bySourceName"]) { key, source -> library.bindSourceName(key, source) }
    try {
        view.audio = KinetoAudioDirector(context, player, library).apply {
            onMiss = { miss -> Log.w(TAG, "No sound: $miss") }
        }
    } catch (error: KinetoRuntimeException) {
        Log.w(TAG, "Sounds unavailable: ${error.message}")
    }
    if (sounds["timeline"] as? Boolean != false) {
        view.timelineAudio = KinetoTimelineAudio(context, library).apply {
            onMissingFile = { clip -> Log.w(TAG, "No file for timeline audio ${clip.fileName}") }
        }
    }
}

private fun bindAll(bindings: Any?, bind: (String, KinetoSoundSource) -> Unit) {
    val map = bindings as? Map<*, *> ?: return
    for ((key, value) in map) {
        val name = key as? String ?: continue
        val source = decodeSource(value as? Map<*, *> ?: continue) ?: continue
        bind(name, source)
    }
}

private fun decodeSource(encoded: Map<*, *>): KinetoSoundSource? =
    when (encoded["kind"]) {
        "asset" -> (encoded["value"] as? String)?.let {
            // A Flutter asset lives under flutter_assets/ in the APK's assets.
            KinetoSoundSource.Asset(
                FlutterInjector.instance().flutterLoader().getLookupKeyForAsset(it),
            )
        }
        "file" -> (encoded["value"] as? String)?.let { KinetoSoundSource.FilePath(it) }
        "bytes" -> (encoded["value"] as? ByteArray)?.let {
            KinetoSoundSource.Bytes(it, encoded["extension"] as? String ?: "")
        }
        else -> null
    }

private const val TAG = "KinetoRuntime"
