# Read the memory of a series

Use ACF and PACF to see how many days count.

[Watch the video](https://matrust.dev/course/1107-correlogram/) (1:14)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Does yesterday matter?**

   The rover's energy goes up and down, and this is its change from day to day. If it went up yesterday, does that say anything about today?

2. **Compare the series with its own past**

   Ask for 20 lags. A lag is a distance in days. Update the diagnostics, and we get two pictures called correlograms.

3. **The ACF: how alike are the days?**

   The ACF compares every day with an earlier one. One day apart the value is 0.59, so a rise often follows a rise. After that it fades away.

4. **What chance can do**

   The dashed lines show how large a value can get by chance alone. Whatever stays between them, I don't build a model on.

5. **The PACF: what does each lag add?**

   Day three is like day one partly because both are like day two. The PACF takes that out. Lag 1 stands out, and from lag 2 on nothing new is added.

6. **The picture to remember**

   The ACF fades and the PACF stops after one lag. That's an autoregressive model of order 1, so today's change depends on yesterday's change and on chance.

7. **A warning sign**

   Look at the energy itself for comparison. Its ACF stays high for many days. When you see that, take a difference first and read the lags afterwards.
