# Review a session

Suppose you added Gate A at four seconds. Was it already there when the first tracks appeared?

1. Pause and drag the **Scene time** slider back to about 1.5 seconds.
2. Check **Reviewing history** and the marker count. The live simulation is paused and edits are disabled.
3. Choose **Play** to replay recorded events. Increase the speed for a long session. Playback stops at the end of the journal.
4. Choose **Return to live** to resume editing. Check that Gate A is back before continuing.

![Timeline at 1.5 of 4 seconds with Reviewing history active and zero markers](images/history.png)

*The selected marker is missing because this view predates its creation. Rewinding did not delete it.*

## Check a replay

At the live end, choose **Compute state hash** under **Session** and note the value. Rewind, replay to the same endpoint without making edits, then compute it again. Matching values are a quick check that replay reproduced the same scene. Camera angle and panel selection can differ.

History lasts only for the current session. Reloading clears the journal.
