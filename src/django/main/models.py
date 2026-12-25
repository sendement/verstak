from django.db import models
from django.urls import reverse


class Category(models.Model):
    name = models.CharField("название", max_length=100, unique=True)

    class Meta:
        verbose_name = "раздел"
        verbose_name_plural = "разделы"
        ordering = ["name"]

    def __str__(self):
        return self.name


class Article(models.Model):
    title = models.CharField("заголовок", max_length=200)
    slug = models.SlugField("адрес", max_length=200, unique=True)
    category = models.ForeignKey(Category, on_delete=models.PROTECT, related_name="articles", verbose_name="раздел")
    text = models.TextField("текст")
    published = models.BooleanField("опубликована", default=False)
    created = models.DateTimeField("создана", auto_now_add=True)

    class Meta:
        verbose_name = "статья"
        verbose_name_plural = "статьи"
        ordering = ["-created"]

    def __str__(self):
        return self.title

    def get_absolute_url(self):
        return reverse("main:article", args=[self.slug])
