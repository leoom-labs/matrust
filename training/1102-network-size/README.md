# Choose the size of a network

Compare 2, 10 and 20 neurons on samples they never learned.

[Watch the video](https://matrust.dev/course/1102-network-size/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Ten neurons were a guess**

   A network with ten neurons predicts the rover's battery voltage, and its validation error is 0.0009. But ten was a guess. Let's try a much smaller one and a larger one.

2. **Two neurons are too stiff**

   Set the size to 2 and train again. The validation error is more than three times as large. Two soft steps can't follow the battery.

3. **The histogram shows how far it misses**

   The error histogram counts how often each error happens. Some samples are off by a quarter of a volt, and that's too much if you want to know when the battery is empty.

4. **Twenty neurons learn the noise**

   Now 20. On the training samples it's the best so far, but validation went up to 0.0013. The extra neurons have learned the noise of these samples, and that's called overfitting.

5. **A good fit can hide it**

   The regression view puts the prediction against the real voltage. All points sit on the line, so this picture looks fine. It takes the validation number to see the difference.

6. **Go back to ten**

   So ten it is. Validation is the lowest of the three, and with the same seed we get the same network back.

7. **Keep the network that won**

   Export it and save its weights and the number of neurons. Choose the size by the validation error, and look at the test error once, at the very end.
