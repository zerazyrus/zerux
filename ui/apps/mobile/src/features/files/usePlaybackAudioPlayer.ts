import { useReleasingSharedObjectWithLifecycle } from "expo";
import { createAudioPlayer } from "expo-audio";

import { disposeAudioPlayer } from "../../lib/audioSession";

/**
 * A player for `uri`, or an empty one for null. Its release goes through the audio session queue,
 * so disposing it cannot deactivate a session that another player or a video already took.
 */
export function usePlaybackAudioPlayer(uri: string | null) {
  return useReleasingSharedObjectWithLifecycle(
    { factory: () => createAudioPlayer(uri), release: disposeAudioPlayer },
    [uri],
  );
}
