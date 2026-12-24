package app.kineto.sample

import android.app.Activity
import android.os.Bundle
import android.util.Log
import android.widget.LinearLayout
import android.widget.TextView
import app.kineto.runtime.KinetoAudioDirector
import app.kineto.runtime.KinetoAudioLibrary
import app.kineto.runtime.KinetoPlayer
import app.kineto.runtime.KinetoPlayerView
import app.kineto.runtime.KinetoRuntimeException
import app.kineto.runtime.KinetoTimelineAudio
import java.io.IOException

/**
 * An independent host: a plain Android app that depends on the runtime's public
 * API and an exported `.kvk`, nothing else. If something is only reachable from
 * inside the runtime module, this file will not compile.
 */
class MainActivity : Activity() {
    lateinit var playerView: KinetoPlayerView
        private set
    lateinit var status: TextView
        private set
    var player: KinetoPlayer? = null
        private set

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        status = TextView(this)
        playerView = KinetoPlayerView(this)
        setContentView(
            LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                fitsSystemWindows = true
                addView(status, LinearLayout.LayoutParams(MATCH, WRAP))
                addView(playerView, LinearLayout.LayoutParams(MATCH, 0, 1f))
            },
        )
        load(intent.getStringExtra(EXTRA_ASSET) ?: DEFAULT_ASSET)
    }

    private fun load(asset: String) {
        try {
            val loaded = KinetoPlayer.loadAsset(this, asset)
            player = loaded
            playerView.player = loaded
            status.text = asset + attachSounds(loaded)
        } catch (error: KinetoRuntimeException) {
            status.text = "Unable to load $asset: ${error.message}"
        } catch (error: IOException) {
            status.text = "Unable to read $asset: ${error.message}"
        }
    }

    /**
     * Plays the document's sounds from the files this app ships under
     * `assets/sounds`, matched by file name the way the iOS reference app matches
     * them. Returns a status suffix naming any sound left without a file.
     */
    private fun attachSounds(loaded: KinetoPlayer): String {
        val library = KinetoAudioLibrary()
        library.bindAssetDirectory(this, SOUNDS_DIR)
        val director = KinetoAudioDirector(this, loaded, library).apply {
            onMiss = { miss -> Log.w(TAG, "No sound: $miss") }
        }
        playerView.audio = director
        playerView.timelineAudio = KinetoTimelineAudio(this, library).apply {
            onMissingFile = { clip -> Log.w(TAG, "No file for timeline clip ${clip.fileName}") }
        }
        val missing = loaded.audioEvents().filter { library.sourceFor(it) == null }
        return if (missing.isEmpty()) "" else " (no file for ${missing.joinToString { it.name }})"
    }

    override fun onDestroy() {
        playerView.audio = null
        playerView.timelineAudio = null
        playerView.player = null
        player?.close()
        player = null
        super.onDestroy()
    }

    companion object {
        const val EXTRA_ASSET = "asset"
        const val DEFAULT_ASSET = "sounds_demo.kvk"
        private const val SOUNDS_DIR = "sounds"
        private const val TAG = "KinetoSample"
        private const val MATCH = LinearLayout.LayoutParams.MATCH_PARENT
        private const val WRAP = LinearLayout.LayoutParams.WRAP_CONTENT
    }
}
