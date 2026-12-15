# Inspect a track

Pause around four seconds, then select **Vehicle trk:2** from **Tracks**. You can also tap its dot. When several dots overlap, use the list to pick by ID.

![Vehicle trk:2 with position, uncertainty, source and a table of observations](images/tracks.png)

*Read the top row of Observation history first. At 0:04.0 the vehicle was observed 1.5 m east and 72.6 m south of the anchor.*

- **Position** uses metres east, north and up. A negative north value means south.
- **Uncertainty** describes horizontal spread. The ring shows one standard deviation, so the object can be outside it.
- **Confidence** is the detector's score. A score of 78.7% does not establish the vehicle's identity.
- **Last seen** tells you how old the observation is. Compare it with scene time before treating a position as current.

Choose **Step** and compare the acquisition time and observation number with the previous row. A tick can pass without a new detection. Use **Clear** to deselect while keeping the track in the scene.
