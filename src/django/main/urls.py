from django.urls import path

from . import views

app_name = "main"

urlpatterns = [
    path("", views.ArticleList.as_view(), name="home"),
    path("articles/<slug:slug>/", views.ArticleDetail.as_view(), name="article"),
]
