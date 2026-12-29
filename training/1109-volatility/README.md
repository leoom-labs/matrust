# Model changing volatility

Forecast how rough a signal will be, hour by hour.

[Watch the video](https://matrust.dev/course/1109-volatility/) (1:24)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Calm days and rough days**

   The rover reports by radio, and the level isn't always steady. This is its change from hour to hour, in decibels. Here it's rough, and here it's calm.

2. **The swing is what we want**

   The average change is always near zero, so there's little to forecast. What changes is the size of the swing, and that's called volatility.

3. **Do rough hours come together?**

   The ARCH test asks if a large change is followed by another large one. Run it. h is one and p is tiny, so yes, they come in groups.

4. **Let the variance have a memory**

   A GARCH model gives the variance a memory. The variance is the square of the typical swing. One past variance and one past change are a good start. Estimate.

5. **Read the two values**

   GARCH is 0.82, so most of the roughness stays for the next hour. ARCH is 0.15, and that's how much a new jump adds to it.

6. **Check what is left**

   Here every change is divided by the swing the model expected. Rough and calm days look much the same now, so the model has caught them.

7. **Forecast the next day**

   Ask for 24 hours, press Forecast and scroll down to the last plot. The grey curve is the variance so far, with its peaks in the rough days.

8. **How rough will it be?**

   For the next day it goes up a little, to 0.76. That's a swing of 0.9 decibels, half of what the roughest hours had.
