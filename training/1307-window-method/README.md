# Design an FIR with a window

One number decides between quiet ripples and a steep edge.

[Watch the video](https://matrust.dev/course/1307-window-method/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The filter we compare with**

   The rover's FIR filter has order 39. It came from a search for the best coefficients. There's an older way that needs no search, the window method.

2. **What a window does**

   In the Filter Designer choose Window as the method. An ideal lowpass would be endlessly long. So the method cuts a piece out of it, and I set its order to 56. Then it fades out both ends.

3. **A hard cut leaves ripples**

   The Kaiser window has one number for this fade, beta. At a half it's nearly a hard cut. The edge is steep, but the ripples are only 21 decibels down.

4. **A softer fade**

   Set beta to 3.4, and both ends fade out more gently. The ripples sink to 42 decibels, and the edge got a little wider.

5. **Too soft**

   At 8 the ripples almost disappear. But now the edge is so wide that at 120 Hz only 20 decibels are gone. So beta trades one for the other.

6. **Let Minimum find both**

   Minimum works both out from our limits, the order and beta. That gives order 56 again.

7. **Compare the two methods**

   So the window needs order 56 where the search needed 39. I take a window when I want a quick filter that I can explain, and Equiripple when every sample counts.
